#!/usr/bin/env python3
"""T406: compare the recorded immediate emitter with the current batch writer."""
import argparse
import json
from pathlib import Path
import shutil
import subprocess
import tempfile
from native_benchmark import build_crate, compiler_version, host_provenance, persist_report, prepare_crate, sha256

ROOT = Path(__file__).resolve().parents[2]
BASE = ROOT / 'scripts/benchmarks/fixtures/input-batching-baseline-event-writer.rs.txt'
MANIFEST = '''[package]
name = "blent-input-batching-replay"
version = "0.0.0"
edition = "2021"
[features]
baseline = []
[dependencies]
libc = "0.2"
serde_json = "1"
'''


def build(root, variant):
    folder = root / variant
    prepare_crate(folder, MANIFEST)
    source = BASE if variant == 'baseline' else ROOT / 'host/src/input/event_writer.rs'
    shutil.copy2(source, folder / 'src/event_writer.rs')
    shutil.copy2(ROOT / 'scripts/benchmarks/input-batching.rs', folder / 'src/main.rs')
    shutil.copy2(ROOT / 'host/tests/fixtures/t406-input-events.json', folder / 'src/events.json')
    features = ['baseline'] if variant == 'baseline' else []
    binary = build_crate(folder, 'blent-input-batching-replay', features=features)
    return binary, sha256(source)


def run(root, rounds, output):
    builds = {variant: build(root, variant) for variant in ['baseline', 'candidate']}
    result = dict(**host_provenance(), source_sha256={variant: data[1] for variant, data in builds.items()},
                  compiler=compiler_version('rustc').strip(), trials=[])
    for sessions in [1, 2, 4]:
        expected = None
        for variant, (binary, _) in builds.items():
            row = json.loads(subprocess.check_output([str(binary), str(sessions), str(rounds)], text=True))
            signatures = [[tuple(device[1:]) for device in lane] for lane in row['lanes']]
            if expected is not None and signatures != expected:
                raise RuntimeError('native-byte stream or count changed')
            expected = signatures
            row.update(variant=variant, binary_sha256=sha256(binary))
            result['trials'].append(row)
        persist_report(output, result)
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--rounds', type=int, default=10000)
    args = parser.parse_args()
    if not 1 <= args.rounds <= 100000:
        parser.error('rounds must be in 1..100000')
    with tempfile.TemporaryDirectory(prefix='blent-input-batching-') as directory:
        run(Path(directory), args.rounds, args.output)


if __name__ == '__main__':
    main()
