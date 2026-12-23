#!/usr/bin/env python3
"""T383: public C pool/damage replay, no EVDI, encoder or desktop attachment."""
import argparse
import itertools
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

from conversion_sources import copy_sources

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from native_supervision import supervise
from native_benchmark import (STRICT_C_FLAGS, alternating_order, build_c, compiler_version,
                              host_provenance, persist_report, sha256, source_hashes)

ROOT = Path(__file__).resolve().parents[2]
DAMAGE = ['empty', 'sparse', 'overlap', 'full']
HARNESS = Path(__file__).with_suffix('.c')
SIMD = ['auto', 'portable', 'avx2', 'ssse3']  # conv_simd_t order


def build(folder, *, scalar=False, dimensions=None):
    folder.mkdir()
    sources = copy_sources(ROOT, folder)
    binary = folder / 'conversion'
    extra = ['-fno-tree-vectorize', '-fno-tree-slp-vectorize'] if scalar else []
    if dimensions is not None:
        width, height = dimensions
        if not all(2 <= size <= 8192 and size % 2 == 0 for size in dimensions):
            raise ValueError('conversion dimensions must be even and within 2..8192')
        extra += [f'-DWIDTH={width}', f'-DHEIGHT={height}']
    build_c(binary, [HARNESS, folder / 'conversion.c',
                     folder / 'frame_exchange.c'],
            flags=[*extra, '-std=c11', *STRICT_C_FLAGS, '-pthread', '-I', str(folder)])
    return binary, sources


def measure(binary, cpus, sessions, workers, scale, damage, multiplier, samples, simd='auto'):
    command = ['taskset', '-c', ','.join(map(str, cpus)), str(binary), str(sessions), str(workers),
               str(scale), str(damage), str(samples), str(multiplier), str(SIMD.index(simd))]
    with tempfile.TemporaryDirectory(prefix='blent-conversion-') as directory:
        root = Path(directory)
        with (root / 'result').open('w+b') as output:
            outcome = supervise(command, Path.cwd(), dict(os.environ), root / 'progress', 30, stdout=output)
            if outcome['status'] != 'completed' or outcome['code'] != 0:
                raise ValueError(f'conversion failed: {outcome}')
            completed = outcome['progress']['completed']
            if completed != sessions * samples:
                raise ValueError(f'conversion completed {completed} of {sessions * samples} lane samples')
            output.seek(0)
            raw = output.read(16385)
            if len(raw) > 16384:
                raise ValueError('conversion result exceeds its four-lane format')
            result = json.loads(raw)
    result['completed_samples'] = completed
    result.update(cpus=cpus, sessions=sessions, workers=workers, scale=scale, damage=DAMAGE[damage], samples=samples, multiplier=multiplier, simd=simd)
    return result


def cases(affinity, quick, large, native):
    if native:
        return itertools.product([affinity], [1, 2, 4], [8], [1], [3], [1])
    if large:
        return itertools.product([affinity], [1, 4], [8, 16, 32, 64, 128], [1], [1, 3], [1, 2, 4])
    if quick:
        return itertools.product([affinity], [1, 4], [1, 8], [1, 2, 4], range(4), [1])
    return itertools.product([affinity, affinity[:4]], [1, 2, 4], [1, 2, 4, 8], [1, 2, 3, 4], range(4), [1])


def check_trial_checksum(expected, row):
    key = (row['sessions'], row['scale'], row['multiplier'])
    actual = [lane['checksum'] for lane in row['lanes']]
    if expected.setdefault(key, actual) != actual:
        raise RuntimeError(f"pixel mismatch for {key}: {row['variant']}")


def run(args, temporary):
    variants = {'candidate': build(temporary / 'candidate')}
    if args.scalar:
        variants['scalar'] = build(temporary / 'scalar', scalar=True)
    host = host_provenance()
    result = dict(**host, compiler=compiler_version('cc').splitlines()[0],
                  parent=subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=ROOT, text=True).strip(),
                  harness_sha256=sha256(HARNESS),
                  harness_sources=source_hashes([HARNESS, HARNESS.with_name('checked_arguments.h'),
                                                 HARNESS.with_name('conversion_exchange.h')]),
                  sources={name: value[1] for name, value in variants.items()}, trials=[])
    expected = {}
    for number, case in enumerate(cases(host['affinity'], args.quick, args.large, args.native)):
        for trial in range(args.trials):
            names = alternating_order(variants, number + trial, forward_on_even=False)
            for name in names:
                row = measure(variants[name][0], *case, args.samples)
                row.update(variant=name, trial=trial)
                check_trial_checksum(expected, row)
                result['trials'].append(row)
            persist_report(args.output, result)
        if number % 24 == 0:
            print(f'T383 completed case {number + 1}', flush=True)
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--samples', type=int, default=24)
    parser.add_argument('--trials', type=int, default=3)
    parser.add_argument('--quick', action='store_true')
    parser.add_argument('--large', action='store_true')
    parser.add_argument('--native', action='store_true')
    parser.add_argument('--scalar', action='store_true')
    args = parser.parse_args()
    if not 1 <= args.samples <= 256 or args.trials < 1:
        parser.error('samples must be 1..256 and trials positive')
    with tempfile.TemporaryDirectory(prefix='blent-conversion-') as folder:
        run(args, Path(folder))


if __name__ == '__main__':
    main()
