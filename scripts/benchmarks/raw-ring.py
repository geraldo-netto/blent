#!/usr/bin/env python3
"""T389: measure a bounded shared-memory prototype and ordinary-page fallbacks."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import json
from pathlib import Path
import shutil
import subprocess
from native_benchmark import (STRICT_C_FLAGS, alternating_order, build_c, compiler_version,
                              host_provenance, persist_report, sha256, source_hashes)

ROOT = Path(__file__).resolve().parents[2]
VARIANTS = [('fifo', 'aligned'), ('fifo', 'anon'), ('fifo', 'thp'), ('ring', 'anon'), ('ring', 'thp')]


def build(folder):
    folder.mkdir()
    source = folder / 'raw-ring.c'
    shutil.copy2(ROOT / 'scripts/benchmarks/raw-ring.c', source)
    shutil.copy2(ROOT / 'scripts/benchmarks/checked_arguments.h', folder / 'checked_arguments.h')
    binary = folder / 'raw-ring'
    build_c(binary, [source], flags=[*STRICT_C_FLAGS, '-std=c11'])
    return binary


def replay(binary, size, frames, sessions, transport, allocation):
    command = [str(binary), str(size), str(frames), transport, allocation]
    def one(_):
        return json.loads(subprocess.check_output(command, text=True, timeout=65))
    with ThreadPoolExecutor(max_workers=sessions) as workers:
        return list(workers.map(one, range(sessions)))


def run(args, binary):
    result = dict(**host_provenance(),
                  compiler=compiler_version('cc'),
                  sha256=sha256(binary), trials=[])
    sources = [binary.with_suffix('.c'), binary.with_name('checked_arguments.h')]
    result['sources'] = source_hashes(sources) if all(path.is_file() for path in sources) else None
    for path in ['enabled', 'shmem_enabled', 'defrag']:
        result[path] = Path('/sys/kernel/mm/transparent_hugepage', path).read_text().strip()
    for case, (size, sessions) in enumerate([(size, n) for size in [1536000, 12441600] for n in [1, 4]]):
        for repeat in range(args.trials):
            variants = alternating_order(VARIANTS, case + repeat, forward_on_even=False)
            for transport, allocation in variants:
                streams = replay(binary, size, args.frames, sessions, transport, allocation)
                result['trials'].append(dict(size=size, frames=args.frames, sessions=sessions, trial=repeat,
                                             transport=transport, allocation=allocation, streams=streams))
                persist_report(args.output, result)
        print(f'T389 ring: case {case + 1}/4', flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--directory', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--trials', type=int, default=5)
    parser.add_argument('--frames', type=int, default=300)
    parser.add_argument('--build-only', action='store_true')
    parser.add_argument('--reuse', action='store_true')
    args = parser.parse_args()
    if args.trials < 1 or not 3 <= args.frames <= 10000:
        parser.error('positive trials and 3..10000 frames required')
    binary = args.directory / 'raw-ring' if args.reuse else build(args.directory)
    if not args.build_only:
        run(args, binary)


if __name__ == '__main__':
    main()
