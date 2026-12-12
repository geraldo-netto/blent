"""Compare counterbalanced 64 KiB blocks; accept both real and sham controls."""
import argparse
import gzip
import json
from pathlib import Path
from statistics import median

from analyze import p95


def validate_pair(selected, pair, sham):
    blocks = sorted((row for row in selected if row['trial'] == pair), key=lambda row: row['combined'])
    labels = [row['combined'] for row in blocks]
    positions = sorted(row['position'] for row in blocks)
    if (labels, positions) != ([False, True], [0, 1]):
        raise ValueError('Each ordered pair needs opposite labels and distinct positions')
    for row in blocks:
        validate_block(row, pair, sham)
    return blocks


def paired_blocks(rows, fps, sham):
    selected = [row for row in rows if row['fps'] == fps]
    if len(selected) != 32:
        raise ValueError('Expected 16 two-block pairs per rate')
    pairs = [validate_pair(selected, pair, sham) for pair in range(16)][4:]
    if sum(a['position'] for a, _ in pairs) != 6:
        raise ValueError('Unbalanced measured order')
    return pairs


def validate_block(row, pair, sham):
    if (row['sham'], row['warmup'], row['payload_bytes'], row['frames']) != (sham, pair < 4, 65536, 60):
        raise ValueError('Unexpected block identity or size')
    if len(row['latency_ns']) != 60 or min(row['latency_ns']) <= 0:
        raise ValueError('Incomplete frame latency evidence')
    for key in ('gc_count', 'jit_ms', 'driver_and_io_allocated_bytes', 'driver_and_io_cpu_ns'):
        if row[key] < 0:
            raise ValueError('Missing VM counters')


def latency_ratio(pair):
    baseline, candidate = pair
    return p95(candidate) / p95(baseline)


def latency_summary(pairs):
    return dict(p95_ratio=median(map(latency_ratio, pairs)),
        p95_ratio_b_first=median(latency_ratio(pair) for pair in pairs if pair[1]['position'] == 0),
        p95_ratio_b_second=median(latency_ratio(pair) for pair in pairs if pair[1]['position'] == 1))


def allocation_summary(pairs):
    return dict(
        cpu_ratio=median(b['driver_and_io_cpu_ns'] / a['driver_and_io_cpu_ns'] for a, b in pairs),
        allocated_bytes_per_frame=[median(pair[i]['driver_and_io_allocated_bytes'] / 60 for pair in pairs)
                                   for i in (0, 1)])


def vm_and_transport_summary(rows):
    return dict(records_per_frame=sorted({row['tls_application_records'] / 60 for row in rows}),
        native_completions_per_frame=sorted({row['native_completions_including_ack'] / 60 for row in rows}),
        gc_collections=sum(row['gc_count'] for row in rows), jit_ms=sum(row['jit_ms'] for row in rows))


def summarize(pairs):
    rows = [row for pair in pairs for row in pair]
    return dict(pairs=len(pairs), **latency_summary(pairs), **allocation_summary(pairs),
                **vm_and_transport_summary(rows))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('results', nargs='+', type=Path)
    args = parser.parse_args()
    output = []
    for path in args.results:
        read = gzip.open if path.suffix == '.gz' else open
        with read(path, 'rt') as stream:
            rows = json.load(stream)
        if len(rows) != 64:
            raise ValueError('Expected burst and paced warmup and measured blocks')
        sham = rows[0]['sham']
        for fps in (0, 60):
            output.append(dict(file=path.name, sham=sham, fps=fps,
                               **summarize(paired_blocks(rows, fps, sham))))
    print(json.dumps(output, indent=2))


if __name__ == '__main__':
    main()
