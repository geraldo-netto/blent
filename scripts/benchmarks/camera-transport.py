#!/usr/bin/env python3
"""T608 real kernel TCP/UDP under netem, only inside a new network namespace."""
import camera_socket as WIRE
import argparse
import concurrent.futures
import json
import os
from pathlib import Path
import resource
import secrets
import socket
import struct
import subprocess
import time
from camera_datagram import Receiver, fragments

SCENARIOS = {
    'clean': ['limit', '256'],
    'loss-jitter': ['delay', '12ms', '6ms', 'distribution', 'normal', 'loss', '0.5%',
                    'reorder', '10%', '50%', 'rate', '20mbit', 'limit', '256'],
    'pressure': ['delay', '10ms', '3ms', 'rate', '2mbit', 'limit', '64'],
}
# Current camera stream contract (T1959, docs/camera-reference.md): bounded
# BLCAM009 greeting, host "OK", per-packet ten-byte receipt with capture count and
# length prefix, then 26-byte host feedback before the next packet.
MAGIC = b'BLCAM009'
CAPABILITIES = bytes(15) + bytes([1, 0, 1, 1, 0])
DEFAULT_BITRATE = (3000, 1000)


def greeting(token, geometry):
    width, height = geometry
    return MAGIC + token.encode() + b'\0\0' + CAPABILITIES + struct.pack('!4H', width, height, width, height) + b'\x07fixture\x0b\xb8\x1e'


def read_greeting(stream, token):
    header = WIRE.exact(stream, 102)
    size = WIRE.exact(stream, 1)[0]
    if not 1 <= size <= 128:
        raise ValueError('invalid encoder name length')
    name = WIRE.exact(stream, size)
    bitrate = int.from_bytes(WIRE.exact(stream, 2), 'big')
    if not all(33 <= byte <= 126 for byte in name) or not 256 <= bitrate <= 20000:
        raise ValueError('invalid encoder report')
    if not 5 <= WIRE.exact(stream, 1)[0] <= 30:
        raise ValueError('unqualified camera rate')
    return greeting_geometry(header, token)


def greeting_geometry(header, token):
    capture, output = struct.unpack('!2H', header[94:98]), struct.unpack('!2H', header[98:])
    valid = (header[:8] == MAGIC and header[8:72] == token.encode() and header[72] <= 1
             and header[73] <= 3 and all(capture + output)
             and capture[0] * output[1] == capture[1] * output[0])
    if not valid:
        raise ValueError('unsupported camera greeting')
    return output


def packet_record(packet):
    return struct.pack('!QBBI', 0, 0, 0, len(packet)) + packet


def feedback(sequence, ceiling, floor):
    return struct.pack('!QQhBBBHHB', sequence, 0, 0, 0, 0, 0, ceiling, floor, 1)


def read_feedback(stream, sequence):
    record = WIRE.exact(stream, 26)
    if struct.unpack('!Q', record[:8])[0] != sequence:
        raise ValueError('unexpected camera feedback')
    return record


def setup(scenario, parent):
    assert os.readlink('/proc/self/ns/net') != parent, 'refuse live network changes'
    for command in [['ip', 'link', 'set', 'lo', 'up'], ['ip', 'link', 'set', 'lo', 'mtu', '1500'],
                    ['ethtool', '-K', 'lo', 'tso', 'off', 'gso', 'off', 'gro', 'off'],
                    ['tc', 'qdisc', 'add', 'dev', 'lo', 'root', 'netem'] + SCENARIOS[scenario]]:
        subprocess.run(command, check=True, capture_output=True, timeout=5)


def tcp_pair(geometry):
    with socket.socket() as listener:
        listener.setsockopt(socket.IPPROTO_TCP, socket.TCP_MAXSEG, 1200)
        listener.bind(('127.0.0.1', 0))
        listener.listen(1)
        sender = socket.socket()
        sender.settimeout(3)
        sender.setsockopt(socket.SOL_SOCKET, socket.SO_SNDBUF, 128*1024)
        sender.setsockopt(socket.IPPROTO_TCP, socket.TCP_MAXSEG, 1200)
        sender.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
        sender.connect(listener.getsockname())
        receiver, _ = listener.accept()
        receiver.settimeout(5)
        token = secrets.token_hex(32)
        sender.sendall(greeting(token, geometry))
        with receiver.makefile('rb') as source:
            if read_greeting(source, token) != geometry:
                raise ValueError('camera geometry changed')
        receiver.sendall(b'OK')
        if sender.recv(2) != b'OK':
            raise ValueError('camera stream refused')
        return sender, receiver


def udp_pair():
    receiver = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    receiver.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 128*1024)
    receiver.bind(('127.0.0.1', 0))
    sender = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    sender.settimeout(3)
    sender.connect(receiver.getsockname())
    return sender, receiver


def receive_tcp(receiver, packets, start):
    rows = []
    with receiver.makefile('rb') as stream:
        for sequence, expected in enumerate(packets):
            revision, status, starts, size = struct.unpack('!QBBI', WIRE.exact(stream, 14))
            assert (revision, status, starts, size) == (0, 0, 0, len(expected))
            assert WIRE.exact(stream, size) == expected
            rows.append(dict(sequence=sequence, age_ms=(time.monotonic()-start-sequence/30)*1000))
            receiver.sendall(feedback(sequence + 1, *DEFAULT_BITRATE))
    return dict(arrivals=rows, complete=rows, expired=0, invalid=0, peak_reassembly_bytes=0)


def send(sender, packets, protocol, key, start):
    delays, acknowledged = [], 0
    with sender.makefile('rb') as replies:
        for sequence, packet in enumerate(packets):
            time.sleep(max(0, start + sequence/30 - time.monotonic()))
            before = time.monotonic()
            if protocol == 'tcp':
                frame = packet_record(packet)
                for offset in range(0, len(frame), 8192):
                    sender.sendall(frame[offset:offset+8192])
                # One packet in flight: the write includes its acceptance feedback.
                read_feedback(replies, sequence + 1)
                acknowledged += 1
            else:
                for part in fragments(key, sequence, packet):
                    sender.send(part)
            delays.append((time.monotonic()-before)*1000)
    return delays, acknowledged


def replay(packets, keys, protocol, geometry):
    sender, receiver = tcp_pair(geometry) if protocol == 'tcp' else udp_pair()
    key, start = secrets.token_bytes(32), time.monotonic() + .1
    reader = Receiver(packets, keys, key, start)
    cpu = time.process_time()
    with sender, receiver, concurrent.futures.ThreadPoolExecutor(max_workers=1) as pool:
        future = pool.submit(receive_tcp, receiver, packets, start) if protocol == 'tcp' else pool.submit(reader.receive, receiver)
        writes, acknowledged = send(sender, packets, protocol, key, start)
        result = future.result(timeout=10)
    result.update(cpu_seconds=time.process_time()-cpu, elapsed_seconds=time.monotonic()-start,
                  max_rss_kib=resource.getrusage(resource.RUSAGE_SELF).ru_maxrss, write_ms=writes,
                  feedback=acknowledged)
    return result


def run(args):
    setup(args.scenario, args.parent_netns)
    packets = WIRE.fixture(args.fixture)
    records = json.loads(args.fixture.with_name('packets.json').read_text())['packets']
    keys = {i for i, p in enumerate(records) if 'K' in p['flags']}
    metadata = json.loads(args.fixture.with_name('fixture.json').read_text())
    result = replay(packets, keys, args.protocol, (metadata['width'], metadata['height']))
    result.update(protocol=args.protocol, scenario=args.scenario, frames=len(packets),
                  netem=SCENARIOS[args.scenario], tcp_mss=1200, udp_payload=1152,
                  qdisc=subprocess.check_output(['tc', '-s', 'qdisc', 'show', 'dev', 'lo'], text=True))
    args.output.write_text(json.dumps(result, indent=2) + '\n')
    print(args.protocol, args.scenario, len(result['arrivals']), '/', len(packets), flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--fixture', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--protocol', choices=['tcp', 'udp'], required=True)
    parser.add_argument('--scenario', choices=SCENARIOS, required=True)
    parser.add_argument('--parent-netns', required=True)
    run(parser.parse_args())


if __name__ == '__main__':
    main()
