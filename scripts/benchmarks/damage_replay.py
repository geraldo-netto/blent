"""Paired, supervised native damage benchmarks."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'mutation'))
from monitor import supervise

ROOT = Path(__file__).resolve().parents[2]
VARIANTS = {
    'damage_regions': [('row', ['-DBLENT_REPLAY_ROWS']), ('span', [])],
    'shared_damage': [('full', ['-DBLENT_BENCH_FULL_DAMAGE=1']), ('damage', ['-DBLENT_BENCH_FULL_DAMAGE=0'])],
}
SOURCES = {
    'damage_regions': ['damage_regions.c', 'conversion.c', 'frame_exchange.c'],
    'shared_damage': ['shared-damage.c', 'conversion.c', 'frame_exchange.c', 'raw_ring.c',
                       'cursor_overlay.c', 'capture_cadence.c', 'capture_stats.c'],
}
ENTRYPOINTS = {'damage_regions': 'damage_regions.py', 'shared_damage': 'shared-damage.py'}


def fixture_headers(sources):
    return ['-D_GNU_SOURCE=', '-include', str(sources / 'frame_exchange_private.h'),
            '-include', str(sources / 'conversion_private.h')]


def build(name, directory):
    sources = ROOT / 'host/evdi'
    for variant, flags in VARIANTS[name]:
        build_variant(name, directory, sources, variant, flags)


def build_variant(name, directory, sources, variant, flags):
    common = ['cc', '-std=c11', '-O3', '-pthread', '-Wall', '-Wextra', '-Werror']
    if name == 'shared_damage':
        common += ['-ffunction-sections', '-fdata-sections', '-Wl,--gc-sections', *fixture_headers(sources)]
    command = [*common, *flags, '-I', str(sources)]
    command += [str(path) for path in source_paths(name, sources)]
    subprocess.run([*command, '-o', str(directory / variant)], check=True)


def source_paths(name, sources):
    driver, *native_sources = SOURCES[name]
    return [ROOT / 'scripts/benchmarks' / driver, *(sources / filename for filename in native_sources)]


def metadata(name):
    sources = ROOT / 'host/evdi'
    paths = list(sources.glob('*.[ch]'))
    paths += [Path(__file__).resolve(), ROOT / 'scripts/benchmarks' / ENTRYPOINTS[name]]
    paths += source_paths(name, sources)
    common = dict(kernel=platform.release(), machine=platform.machine(),
                  compiler=subprocess.check_output(['cc', '--version'], text=True).splitlines()[0])
    hashes = {str(path.relative_to(ROOT)): hashlib.sha256(path.read_bytes()).hexdigest() for path in paths}
    if name == 'damage_regions':
        return dict(revision=revision(), **common, source_sha256=hashes)
    return dict(revision=revision(), controls={'full': 'invalidate all slots', 'damage': 'retain per-slot damage'},
                **common, sources=hashes)


def revision():
    return subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=ROOT, text=True).strip()


def replay(directory, trial, scale, mode, variant, name):
    evidence = directory / f'{trial}-{scale}-{mode}-{variant}'
    with evidence.with_suffix('.out').open('w+b') as data:
        result = supervise([str(directory / variant), str(scale), str(mode)], directory, dict(os.environ),
                           evidence.with_suffix('.log'), 30, stdout=data)
        evidence.with_suffix('.json').write_text(json.dumps(result) + '\n')
        data.flush()
        output_size = data.tell()
        data.seek(0)
        line = data.read(16385)
    if result['status'] != 'completed' or result['code'] != 0:
        raise ValueError(f'{variant} replay incomplete: {result}')
    validate_output_size(variant, output_size, len(line))
    validate_progress(name, variant, result)
    row = json.loads(line)
    validate_sample_set(name, variant, scale, mode, row)
    return row


def validate_output_size(variant, output_size, read_size):
    if output_size > 16384 or read_size > 16384:
        raise ValueError(f'{variant} replay exceeds 16 KiB output bound')


def validate_progress(name, variant, result):
    if name == 'shared_damage' and result['progress']['completed'] != 400:
        raise ValueError(f'{variant} replay lacks complete 400-sample evidence')


def validate_sample_set(name, variant, scale, mode, row):
    if name == 'shared_damage' and (row.get('scale'), row.get('mode'), row.get('samples')) != (scale, mode, 400):
        raise ValueError(f'{variant} replay returned another sample set')


def pair(directory, trial, scale, mode, name):
    rows = []
    order = [variant for variant, _ in VARIANTS[name]]
    if trial % 2:
        order.reverse()
    for variant in order:
        row = replay(directory, trial, scale, mode, variant, name)
        row.update(variant=variant, trial=trial)
        rows.append(row)
    require_matching_checksum(rows, name)
    return rows


def require_matching_checksum(rows, name):
    label = 'Frame' if name == 'damage_regions' else 'Published pixel'
    if rows[0]['checksum'] != rows[1]['checksum']:
        raise ValueError(f'{label} checksum mismatch: {rows}')


def main(name):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('output', type=Path, help='new directory for binaries and raw results')
    parser.add_argument('--trials', type=int, choices=range(1, 10), default=5)
    args = parser.parse_args()
    directory = args.output.resolve()
    directory.mkdir(parents=True)
    build(name, directory)
    (directory / 'metadata.json').write_text(json.dumps(metadata(name), indent=2) + '\n')
    run_trials(name, directory, args.trials)


def run_trials(name, directory, trials):
    rows = []
    cases = [(scale, mode) for scale in range(1, 5) for mode in range(5 if name == 'damage_regions' else 3)]
    for trial in range(trials):
        for scale, mode in cases:
            rows.extend(pair(directory, trial, scale, mode, name))
        (directory / 'raw.json').write_text(json.dumps(rows, indent=2) + '\n')
        print(f'Trial {trial + 1} complete', flush=True)
