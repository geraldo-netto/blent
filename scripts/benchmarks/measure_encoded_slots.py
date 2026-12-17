"""Compare T2612 against the five-byte writev pipe on identical encoded packets."""
import argparse
from collections import deque
import json
import math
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


def sample(owner, expected, retained):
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
    return ready - start, consumed - start


def run(packets, shared):
    expected = [(len(data), key, zlib.crc32(data)) for data, key in packets]
    retained = deque()
    child = child_cpu()
    parent = time.process_time_ns()
    with wire.channel(packets, shared) as owner:
        times = [sample(owner, record, retained) for record in expected]
    cpu = time.process_time_ns() - parent + 1e9 * (child_cpu() - child)
    ready, consumed = zip(*times)
    total = sum(size for size, _, _ in expected)
    return dict(shared=shared, packets=len(packets), bytes=total,
                payload_copy_bytes=total if shared else total * 2,
                cpu_us=cpu / 1000 / len(packets),
                ready_us=[percentile(ready, p) for p in (50, 95, 99)],
                consumed_us=[percentile(consumed, p) for p in (50, 95, 99)])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("stream", help="concatenated worker headers and payloads")
    args = parser.parse_args()
    with open(args.stream, "rb") as source:
        packets = load(source)
    for i in range(10):
        for shared in (i % 2 == 0, i % 2 != 0):
            print(json.dumps(run(packets, shared)), flush=True)


if __name__ == "__main__":
    main()
