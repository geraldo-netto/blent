#!/usr/bin/env python3
"""Pretend to be a tablet on the loopback ports.

Connects to the daemon's input WebSocket and video stream for one slot,
authenticates with the session token, reports a resolution, and acks every
complete frame it receives - enough to drive a pipeline without a device.
ACKs represent receipt with synthetic decode_us, not actual decoding/rendering.
Used together with BLENT_FAKE_TABLET=<serial> and max_tablets > 1 to test
a second slot with a single physical tablet.

    scripts/fake-tablet.py --slot 1 --seconds 20
"""
import argparse, base64, json, os, socket, struct, sys, time
from contextlib import closing

MAX_VIDEO_PACKET = 8 * 1024 * 1024 + 1  # Same bound as Android.
DRAIN_BYTES = 64 * 1024
MAX_UPGRADE_BYTES = 16 * 1024
MAX_GREETING_BYTES = 64 * 1024
SETUP_SECONDS = 5
DEFAULT_PORTS = (8890, 8891)

def runtime_dir():
    # T242: same selection order as common/src/linux/runtime.rs. This client
    # only locates an existing token; the daemon creates/validates the directory.
    base = os.environ.get("XDG_RUNTIME_DIR")
    if base is None or not os.path.isdir(base):
        base = f"/run/user/{os.getuid()}"
    if not os.path.isdir(base):
        base = os.path.join(os.environ.get("HOME", "/tmp"), ".cache")
    return os.path.join(os.path.realpath(base), "blent")

class BufferedSocket:
    """Keep bytes received after the HTTP upgrade for the first WS frame."""
    def __init__(self, sock, pending):
        self.sock, self.pending = sock, memoryview(pending)

    def recv(self, size):
        if self.pending:
            result, self.pending = self.pending[:size], self.pending[size:]
            return result.tobytes()
        return self.sock.recv(size)

    def recv_into(self, buffer):
        if self.pending:
            count = min(len(buffer), len(self.pending))
            buffer[:count] = self.pending[:count]
            self.pending = self.pending[count:]
            return count
        return self.sock.recv_into(buffer)

    def __getattr__(self, name):
        return getattr(self.sock, name)


def setup_deadline(deadline):
    return time.monotonic() + SETUP_SECONDS if deadline is None else deadline


def setup_remaining(deadline):
    remaining = deadline - time.monotonic()
    if remaining <= 0:
        raise TimeoutError("control setup deadline expired")
    return remaining


class SetupReader:
    def __init__(self, sock, deadline):
        self.sock, self.deadline = sock, deadline

    def read(self, operation, request):
        self.sock.settimeout(setup_remaining(self.deadline))
        result = operation(request)
        setup_remaining(self.deadline)
        return result

    def recv(self, size):
        return self.read(self.sock.recv, size)

    def recv_into(self, buffer):
        return self.read(self.sock.recv_into, buffer)


def read_upgrade(reader):
    response = bytearray()
    while len(response) < MAX_UPGRADE_BYTES:
        chunk = reader.recv(min(4096, MAX_UPGRADE_BYTES - len(response)))
        if not chunk:
            raise RuntimeError("handshake: connection closed")
        response.extend(chunk)
        separator = response.find(b"\r\n\r\n", max(0, len(response) - len(chunk) - 3))
        if separator >= 0:
            status = response.split(b"\r\n", 1)[0]
            if b" 101 " not in status:
                raise RuntimeError("handshake failed: " + status.decode())
            return response[separator + 4:]
    raise ValueError("control upgrade header exceeds its byte limit")


def ws_connect(port, *, deadline=None):
    deadline = setup_deadline(deadline)
    sock = socket.create_connection(("127.0.0.1", port), timeout=setup_remaining(deadline))
    try:
        key = base64.b64encode(os.urandom(16)).decode()
        sock.settimeout(setup_remaining(deadline))
        sock.sendall((f"GET / HTTP/1.1\r\nHost: 127.0.0.1\r\nUpgrade: websocket\r\n"
                      f"Connection: Upgrade\r\nSec-WebSocket-Key: {key}\r\n"
                      f"Sec-WebSocket-Version: 13\r\n\r\n").encode())
        return BufferedSocket(sock, read_upgrade(SetupReader(sock, deadline)))
    except BaseException:
        sock.close()
        raise


def ws_send(s, obj):
    payload = json.dumps(obj).encode()
    mask = os.urandom(4)
    masked = bytes(b ^ mask[i % 4] for i, b in enumerate(payload))
    if len(payload) < 126:
        hdr = bytes([0x81, 0x80 | len(payload)])
    else:
        hdr = bytes([0x81, 0x80 | 126]) + struct.pack(">H", len(payload))
    s.sendall(hdr + mask + masked)

def greeting_length(reader, length):
    if length == 126:
        length = struct.unpack(">H", read_exact(reader, 2))[0]
    elif length == 127:
        length = struct.unpack(">Q", read_exact(reader, 8))[0]
    if length > MAX_GREETING_BYTES:
        raise ValueError(f"invalid greeting length: {length}")
    return length


def ws_recv_text(sock, *, deadline=None):
    reader = SetupReader(sock, setup_deadline(deadline))
    try:
        head = read_exact(reader, 2)
        if head[0] & 0x0F != 1:
            return None
        return read_exact(reader, greeting_length(reader, head[1] & 0x7F)).decode(errors="replace")
    except EOFError:
        return None


def read_exact_into(sock, buffer):
    """Fill caller-owned storage; every short read preserves the exact bytes."""
    view = memoryview(buffer)
    offset = 0
    while offset < len(view):
        count = sock.recv_into(view[offset:])
        if not count:
            raise EOFError
        offset += count


def read_exact(sock, size):
    buffer = bytearray(size)
    read_exact_into(sock, buffer)
    return buffer


def drain_exact(sock, size, scratch):
    view = memoryview(scratch)
    while size:
        count = min(size, len(view))
        read_exact_into(sock, view[:count])
        size -= count


def read_video_packet(video, header, scratch):
    view = memoryview(header)
    read_exact_into(video, view[:4])
    length = struct.unpack_from(">I", header)[0]
    if length <= 1 or length > MAX_VIDEO_PACKET:
        raise ValueError(f"invalid video length: {length}")
    read_exact_into(video, view[4:5])
    kind = header[4]
    remaining, sequence = length - 1, None
    if kind == 1:
        if length <= 5:
            raise ValueError("frame has no payload")
        read_exact_into(video, view[:4])
        sequence = struct.unpack_from(">I", header)[0]
        remaining -= 4
    elif kind == 2:
        read_liveness(video, length, header)
        return kind, length, None
    elif kind != 0:
        raise ValueError(f"unknown video type: {kind}")
    drain_exact(video, remaining, scratch)
    return kind, length, sequence


def read_liveness(video, length, header):
    if length != 2:
        raise ValueError("invalid liveness length")
    read_exact_into(video, memoryview(header)[:1])
    if header[0] != 1:
        raise ValueError("invalid liveness version")


def receive_video(video, control, seconds):
    frames = 0
    got_config = False
    t_end = time.monotonic() + seconds
    seq_last = None
    header, scratch = bytearray(5), bytearray(DRAIN_BYTES)
    while time.monotonic() < t_end:
        try:
            kind, length, sequence = read_video_packet(video, header, scratch)
        except (socket.timeout, EOFError):
            break
        if kind == 0:
            got_config = True
            print(f"codec config: {length-1} bytes")
        elif kind == 1:
            frames += 1
            seq_last = sequence
            # This message acknowledges receipt only. The fake
            # decode_us is explicitly synthetic; it is not tablet latency.
            ws_send(control, {"type": "rendered", "seq": sequence, "decode_us": 1000})
    return got_config, frames, seq_last


class VideoReadWindow:
    """Apply one observation deadline across all fragmented video reads."""

    def __init__(self, source, seconds):
        self.source = source
        self.deadline = time.monotonic() + seconds
        self.idle_timeout = source.gettimeout()
        self.failure = None

    def recv_into(self, buffer):
        remaining = self.deadline - time.monotonic()
        if remaining <= 0:
            raise socket.timeout
        timeout = remaining if self.idle_timeout is None else min(remaining, self.idle_timeout)
        self.source.settimeout(timeout)
        try:
            count = self.source.recv_into(buffer)
        except socket.timeout:
            if time.monotonic() < self.deadline:
                self.failure = "video stalled before the observation finished"
            raise
        if not count:
            self.failure = "video stream ended before the observation finished"
        return count

    def completed(self):
        return self.failure is None and time.monotonic() >= self.deadline


def observe_video(video, control, seconds):
    window = VideoReadWindow(video, seconds)
    try:
        got_config, frames, seq_last = receive_video(window, control, seconds)
    except ValueError as error:
        print(f"invalid video packet: {error}", file=sys.stderr)
        print("RESULT: FAIL")
        return 1
    if window.failure:
        print(window.failure, file=sys.stderr)
    print(f"frames: {frames}, config: {got_config}, last seq: {seq_last}")
    print("ACKs: received frames; decode_us=1000 is synthetic, no decode/render measurement")
    ok = window.completed() and got_config and frames > 0
    print("RESULT:", "OK" if ok else "FAIL")
    return 0 if ok else 1


def token_for_slot(slot):
    name = "token" if slot == 0 else f"token-{slot}"
    with open(os.path.join(runtime_dir(), name)) as stream:
        return stream.read().strip()


def ports_for_slot(video, control, slot):
    if (video, control) == (None, None):
        video, control = DEFAULT_PORTS
    elif video is None or control is None:
        raise ValueError("supply both --video-port and --input-port")
    # Validate the earlier slots with the same two-port stride as the daemon.
    ports = [base + 2 * index for index in range(slot + 1) for base in (video, control)]
    if not all(1 <= port <= 65535 for port in ports):
        raise ValueError("video and input slot ports must be between 1 and 65535")
    if len(set(ports)) != len(ports):
        raise ValueError("video and input listener ports overlap")
    return ports[-2], ports[-1]


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--slot", type=int, choices=range(4), default=1)
    ap.add_argument("--seconds", type=int, default=20)
    ap.add_argument("--width", type=int, default=2560)
    ap.add_argument("--height", type=int, default=1600)
    ap.add_argument("--video-port", type=int, help="daemon video port before the slot offset (default 8890)")
    ap.add_argument("--input-port", type=int, help="daemon input port before the slot offset (default 8891)")
    ap.add_argument("--no-token", action="store_true", help="skip auth, to check we get dropped")
    a = ap.parse_args()
    try:
        vport, iport = ports_for_slot(a.video_port, a.input_port, a.slot)
    except ValueError as error:
        ap.error(str(error))
    token = None
    if not a.no_token:
        token = token_for_slot(a.slot)

    deadline = setup_deadline(None)
    with closing(ws_connect(iport, deadline=deadline)) as ws:
        if token:
            ws.settimeout(setup_remaining(deadline))
            ws_send(ws, {"type": "auth", "token": token})
        greeting = ws_recv_text(ws, deadline=deadline)
        print("greeting:", greeting)
        if not greeting:
            print("dropped before greeting (expected without a token)")
            return 0 if a.no_token else 1
        ws.settimeout(SETUP_SECONDS)
        ws_send(ws, {"type": "resolution", "width": a.width, "height": a.height,
                     "width_mm": 300, "height_mm": 190})
        print(f"reported {a.width}x{a.height}")
        with closing(socket.create_connection(("127.0.0.1", vport), timeout=10)) as video:
            if token:
                video.sendall(token.encode())
            return observe_video(video, ws, a.seconds)


if __name__ == "__main__":
    sys.exit(main())
