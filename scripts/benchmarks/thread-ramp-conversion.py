#!/usr/bin/env python3
"""T600: exact production conversion pool; isolated CPU replay, no device capture."""
import conversion
import argparse
from pathlib import Path
from native_benchmark import compiler_version, persist_report
import thread_ramp_common as C


def run(args):
    args.output.mkdir(parents=True)
    binary, sources = conversion.build(args.output / 'build', dimensions=(args.width, args.height))
    results = []
    expected = {}
    info = C.metadata([Path(__file__), Path(C.__file__), Path(conversion.__file__),
                       C.ROOT / 'scripts/benchmarks/conversion.c'])
    info.update(compiler=compiler_version('cc').splitlines()[0], production_sources=sources, width=args.width, height=args.height,
                boundary='scale-1 isolated unpaced conversion; no encode/USB/render', samples=256)
    persist_report(args.output / 'metadata.json', info)
    for repeat, workers in C.order():
        for damage in [1, 3]:
            row = conversion.measure(binary, info['affinity'], 1, workers, 1, damage, 1, 256)
            row.update(repeat=repeat)
            conversion.check_trial_checksum(expected, dict(row, variant='production'))
            results.append(row)
        persist_report(args.output / 'results.json', results)
        print('conversion', repeat, workers, flush=True)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--width', type=int, default=1280)
    parser.add_argument('--height', type=int, default=800)
    run(parser.parse_args())
