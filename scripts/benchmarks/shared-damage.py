#!/usr/bin/env python3
"""T570/T1720: paired current-source publication policies; no display/device changes."""
import argparse
import hashlib
import json
from pathlib import Path
import platform
import subprocess
import os
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'mutation'))
from monitor import supervise

ROOT = Path(__file__).resolve().parents[2]


def fixture_headers(sources):
    """Current private fixture layouts; missing contracts are build errors."""
    return ['-D_GNU_SOURCE=', '-include', str(sources / 'frame_exchange_private.h'),
            '-include', str(sources / 'conversion_private.h')]


def build(directory):
    sources = ROOT / 'host/evdi'
    for variant, full in [('full', 1), ('damage', 0)]:
        subprocess.run(['cc', '-std=c11', '-O3', '-pthread', '-Wall', '-Wextra', '-Werror',
                        '-ffunction-sections', '-fdata-sections', '-Wl,--gc-sections',
                        f'-DBLENT_BENCH_FULL_DAMAGE={full}', *fixture_headers(sources),
                        '-I', str(sources), str(ROOT / 'scripts/benchmarks/shared-damage.c'),
                        *[str(sources / name) for name in
                          ['conversion.c', 'frame_exchange.c', 'raw_ring.c', 'cursor_overlay.c',
                           'capture_cadence.c', 'capture_stats.c']],
                        '-o', str(directory / variant)], check=True)


def replay(directory, trial, scale, mode, variant):
    evidence = directory / f'{trial}-{scale}-{mode}-{variant}'
    with evidence.with_suffix('.out').open('w+b') as data:
        result = supervise([str(directory / variant), str(scale), str(mode)], directory, dict(os.environ),
                           evidence.with_suffix('.log'), 30, stdout=data)
        evidence.with_suffix('.json').write_text(json.dumps(result) + '\n')
        if result['status'] != 'completed' or result['code'] != 0:
            raise ValueError(f'{variant} replay incomplete: {result}')
        data.seek(0)
        line = data.read(16385)
    if len(line) > 16384 or result['progress']['completed'] != 400:
        raise ValueError(f'{variant} replay lacks the complete 400-sample evidence')
    row = json.loads(line)
    if (row['scale'], row['mode'], row['samples']) != (scale, mode, 400):
        raise ValueError(f'{variant} replay returned another sample set')
    return row


def pair(directory, trial, scale, mode):
    rows = []
    order = ['full', 'damage'] if trial % 2 == 0 else ['damage', 'full']
    for variant in order:
        row = replay(directory, trial, scale, mode, variant)
        row.update(variant=variant, trial=trial)
        rows.append(row)
    if rows[0]['checksum'] != rows[1]['checksum']:
        raise ValueError(f'Published pixel checksum mismatch: {rows}')
    return rows


def metadata():
    paths = list((ROOT / 'host/evdi').glob('*.[ch]'))
    paths += [Path(__file__).resolve(), ROOT / 'scripts/benchmarks/shared-damage.c']
    return dict(controls={"full": "invalidate all slots", "damage": "retain per-slot damage"}, kernel=platform.release(), machine=platform.machine(),
                compiler=subprocess.check_output(['cc', '--version'], text=True).splitlines()[0],
                sources={str(p.relative_to(ROOT)): hashlib.sha256(p.read_bytes()).hexdigest() for p in paths})


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('output', type=Path)
    parser.add_argument('--trials', type=int, choices=range(1, 10), default=5)
    args = parser.parse_args()
    directory = args.output.resolve()
    directory.mkdir(parents=True)
    build(directory)
    (directory / 'metadata.json').write_text(json.dumps(metadata(), indent=2) + '\n')
    rows = []
    for trial in range(args.trials):
        for scale in range(1, 5):
            for mode in range(3):
                rows.extend(pair(directory, trial, scale, mode))
        (directory / 'raw.json').write_text(json.dumps(rows, indent=2) + '\n')
        print(f'Trial {trial + 1} complete', flush=True)


if __name__ == '__main__':
    main()
