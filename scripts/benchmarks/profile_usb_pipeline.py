"""Stock production encoder policy over a separately measured USB replay route."""
import codec_latency as LATENCY
import json
import math
import mmap
import os
from pathlib import Path
import select
import struct
import subprocess
import time
from profile_usb_wire import TeePackets
import profile_process as owned


ROOT = Path(__file__).resolve().parents[2]
MIN_GATHER_PAYLOAD = 1024


def policies(fps, bitrate, quality):
    return json.loads(owned.output([
        'cargo', 'run', '--offline', '--locked', '-p', 'blent-config', '--example', 'encoder-options', '--',
        str(fps), str(bitrate), str(quality)], cwd=ROOT))


def command(profile, meta, render_node, *, key_interval_us=1_000_000):
    encoder = profile['encoder']
    vaapi = encoder.endswith('_vaapi')
    args = ['ffmpeg', '-nostdin', '-hide_banner', '-loglevel', 'error']
    if vaapi:
        args += ['-vaapi_device', render_node]
    args += ['-probesize', '32', '-analyzeduration', '0', '-flags', 'low_delay',
             '-color_primaries', 'bt709', '-color_trc', 'bt709', '-colorspace', 'bt709', '-color_range', 'tv',
             '-f', 'rawvideo', '-pix_fmt', 'nv12', '-s', f'{meta["width"]}x{meta["height"]}',
             '-framerate', str(meta['fps']), '-use_wallclock_as_timestamps', '1', '-i', 'pipe:0']
    timing = (ROOT / 'host/src/capture-timing.ffgraph').read_text().rstrip()
    deadline = (ROOT / 'host/src/keyframe-deadline.ffexpr').read_text().strip()
    args += ['-vf', timing + (',format=nv12,hwupload' if vaapi else ''), '-enc_time_base', '1:1000000',
             '-c:v', encoder, '-fps_mode', 'passthrough', '-force_key_frames',
             deadline.replace('INTERVAL_US', str(key_interval_us))]
    args += [value for pair in profile['options'] for value in pair]
    return args + ['-map', '0:v:0', '-f', 'tee',
                   '[f=framecrc:flush_packets=1]pipe:1|[f=data:flush_packets=1]pipe:1']


def wait_writable(fd, deadline):
    remaining = deadline - time.monotonic()
    if remaining <= 0:
        raise TimeoutError('timed out')
    poll = select.poll()
    poll.register(fd, select.POLLOUT)
    if not poll.poll(math.ceil(remaining * 1000)):
        raise TimeoutError('timed out')


def write_packet_suffix(fd, header, payload, offset):
    if offset == 0:
        return os.writev(fd, (header, payload))
    if offset < len(header):
        return os.writev(fd, (header[offset:], payload))
    with memoryview(payload)[offset - len(header):] as suffix:
        return os.writev(fd, (suffix,))


def send_packet(connection, header, payload):
    timeout = connection.gettimeout() if len(payload) >= MIN_GATHER_PAYLOAD else None
    if not timeout or not hasattr(os, 'writev') or not hasattr(select, 'poll'):
        connection.sendall(header + payload)
        return
    # Positive Python socket timeouts already make the fd nonblocking.
    # Preserve the shared socket timeout used by the concurrent ACK reader.
    deadline = time.monotonic() + timeout
    fd = connection.fileno()
    size = len(header) + len(payload)
    offset = 0
    while offset < size:
        if time.monotonic() >= deadline:
            raise TimeoutError('timed out')
        try:
            progress = write_packet_suffix(fd, header, payload, offset)
        except BlockingIOError:
            wait_writable(fd, deadline)
            continue
        if not progress:
            raise ConnectionError('replay packet write made no progress')
        offset += progress


class PacketDelivery:
    def __init__(self, connection, offset, encoded):
        self.connection, self.offset, self.encoded = connection, offset, encoded
        self.parser, self.rows = TeePackets(), []

    def read(self, stream):
        data = os.read(stream.fileno(), 65536)
        for payload, pts in self.parser.feed(data):
            sequence = self.offset + len(self.rows) + 1
            at = time.monotonic_ns()
            send_packet(self.connection, struct.pack('!III', 0, sequence, len(payload)), payload)
            self.rows.append(dict(sequence=sequence, pts=pts, bytes=len(payload), ready_ns=at,
                                  sent_ns=time.monotonic_ns()))
            self.encoded.write(payload)
        if not data:
            self.parser.finish()
        return bool(data)


def pump(process, view, meta, connection, acks, offset, encoded):
    packets = PacketDelivery(connection, offset, encoded)
    deadline = time.monotonic() + meta['frames'] / meta['fps'] + 8

    def check_replay(wait):
        if acks.failure or acks.closed:
            raise RuntimeError(acks.failure or 'replay closed before encoder completed')
        return min(.5, wait)

    frames = LATENCY.pace_streams(process, view, meta, deadline, packets, check_replay)
    if owned.wait(process, timeout=LATENCY.remaining(deadline)) != 0:
        raise RuntimeError('stock encoder failed')
    if len(packets.rows) != meta['frames']:
        raise ValueError('encoded frame count differs from raw input')
    return dict(frames=frames, packets=packets.rows, headers=packets.parser.headers)


def phase(args, row, meta, profile, connection, acks, offset, folder):
    paced = dict(meta, fps=row['rate'], frames=row['rate'] * row['seconds'])
    command_line = command(profile, meta, args.vaapi_device)
    source = args.corpus / (row['scene'] + '.nv12')
    size = paced['frames'] * meta['width'] * meta['height'] * 3 // 2
    with source.open('rb') as pixels, (folder / 'ffmpeg.log').open('wb') as log, \
            (folder / 'encoded.h264').open('wb') as encoded, mmap.mmap(pixels.fileno(), size, access=mmap.ACCESS_READ) as raw:
        process = owned.start(command_line, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=log, bufsize=0)
        try:
            with memoryview(raw) as view:
                result = pump(process, view, paced, connection, acks, offset, encoded)
        finally:
            owned.close(process)
    result.update(command=command_line, rate=row['rate'], frames_expected=paced['frames'])
    return result
