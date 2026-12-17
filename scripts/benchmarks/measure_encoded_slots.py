"""Compare T2612 against the five-byte writev pipe on identical encoded packets."""
import argparse
from collections import deque
import json
from functools import partial
import math
import mmap
import struct
import resource
import time
import zlib

import encoded_slots as wire


def load(source):
    packets = []
    remaining = 64 * 1024 * 1024
    while header := source.read(wire.HEADER.size):
        size, key = wire.parse(header)
        if size > remaining or len(packets) == 4096:
            raise ValueError("benchmark input exceeds 64 MiB or 4096 packets")
        payload = source.read(size)
        if len(payload) != size:
            raise EOFError("truncated benchmark input")
        packets.append((payload, key))
        remaining -= size
    if not packets:
        raise ValueError("empty benchmark input")
    return packets


def percentile(values, percent):
    return sorted(values)[math.ceil(len(values) * percent / 100) - 1] / 1000


def child_cpu():
    usage = resource.getrusage(resource.RUSAGE_CHILDREN)
    return usage.ru_utime + usage.ru_stime


class PacketClock:
    # Parent owns the mapping through worker reap. Each timestamp is published
    # once before the child writes the corresponding packet or sealed reply.
    def __init__(self, stamps, fps):
        self.stamps = stamps
        self.period = 1_000_000_000 // fps
        self.next = None

    def available(self, sequence):
        if self.next is None:
            self.next = time.monotonic_ns() + self.period
        remaining = self.next - time.monotonic_ns()
        if remaining > 0:
            time.sleep(remaining / 1e9)
        struct.pack_into("Q", self.stamps, sequence * 8, time.monotonic_ns())
        self.next += self.period

    def timestamp(self, sequence):
        return struct.unpack_from("Q", self.stamps, sequence * 8)[0]


def sample(owner, expected, retained, clock, sequence):
    if len(retained) == wire.CREDITS:
        retained.popleft().close()
    start = time.monotonic_ns()
    lease = owner.pull()
    retained.append(lease)
    ready = time.monotonic_ns()
    observed = len(lease.data), lease.key, zlib.crc32(lease.data)
    consumed = time.monotonic_ns()
    if observed != expected:
        raise ValueError("different packet")
    release = clock.timestamp(sequence) if clock else start
    if not start <= release <= ready:
        raise ValueError("invalid producer timestamp")
    return ready - release, consumed - release, ready - start


def run(packets, shared, fps=0):
    if not 0 <= fps <= 240 or not 1 <= len(packets) <= 4096:
        raise ValueError("invalid pacing or packet count")
    if not fps:
        return transfer(packets, shared, None, fps)
    with mmap.mmap(-1, 8 * len(packets)) as stamps:
        return transfer(packets, shared, PacketClock(stamps, fps), fps)


def transfer(packets, shared, clock, fps):
    expected = [(len(data), key, zlib.crc32(data)) for data, key in packets]
    retained = deque()
    child = child_cpu()
    parent = time.process_time_ns()
    worker = partial(wire.produce, available=clock.available) if clock else wire.produce
    with wire.channel(packets, shared, worker) as owner:
        times = [sample(owner, record, retained, clock, i) for i, record in enumerate(expected)]
    cpu = time.process_time_ns() - parent + 1e9 * (child_cpu() - child)
    ready, consumed, occupied = zip(*times)
    total = sum(size for size, _, _ in expected)
    return dict(shared=shared, fps=fps, packets=len(packets), bytes=total,
                payload_copy_bytes=total if shared else total * 2,
                cpu_us=cpu / 1000 / len(packets),
                request_to_ready_us=[percentile(occupied, p) for p in (50, 95, 99)],
                ready_us=[percentile(ready, p) for p in (50, 95, 99)],
                consumed_us=[percentile(consumed, p) for p in (50, 95, 99)])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("stream", help="concatenated worker headers and payloads")
    parser.add_argument("--fps", type=int, default=0,
                        help="1..240 grants before simulated packet availability, 0 times complete request")
    args = parser.parse_args()
    with open(args.stream, "rb") as source:
        packets = load(source)
    for i in range(10):
        for shared in (i % 2 == 0, i % 2 != 0):
            print(json.dumps(run(packets, shared, args.fps)), flush=True)


if __name__ == "__main__":
    main()
