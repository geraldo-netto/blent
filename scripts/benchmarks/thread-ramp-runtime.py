#!/usr/bin/env python3
"""T600: isolated Tokio worker ramp over production queue/storage modules."""
import argparse
import json
from pathlib import Path
import shutil
import subprocess
import tomllib
from native_benchmark import build_crate, compiler_version, persist_report, prepare_crate
import thread_ramp_common as C


def build(folder):
    host = json.dumps(str(C.ROOT / 'host'))
    workspace = tomllib.loads((C.ROOT / 'Cargo.toml').read_text())
    adapter = C.ROOT / workspace['patch']['crates-io']['hex-slice']['path']
    manifest = f'''[package]
name = "blent-runtime-ramp"
version = "0.0.0"
edition = "2021"
[dependencies]
tokio = {{ version = "1", features = ["full"] }}
libc = "0.2"
serde_json = "1"
blent = {{ path = {host}, default-features = false }}
[patch.crates-io]
hex-slice = {{ path = {json.dumps(str(adapter))} }}
[workspace]
'''
    source = prepare_crate(folder, manifest, lockfile=C.ROOT / 'Cargo.lock')
    paths = [C.ROOT / name for name in [
        'Cargo.toml', 'Cargo.lock', 'host/Cargo.toml', 'host/src/video_queue.rs', 'host/src/video_queue/viewers.rs',
        'host/src/media.rs', 'host/src/media_storage.rs', 'host/src/capture_contract.rs',
    ]]
    shutil.copy2(Path(__file__).with_suffix('.rs'), source / 'main.rs')
    return build_crate(folder, 'blent-runtime-ramp'), paths


def run(args):
    args.output.mkdir(parents=True)
    binary, paths = build(args.output / 'build')
    helper = args.output / 'build/src/native_measurement.rs'
    info = C.metadata([*paths, Path(__file__), Path(__file__).with_suffix('.rs'), Path(C.__file__), helper])
    info['compiler'] = compiler_version('rustc').strip()
    info['boundary'] = 'synthetic 64KiB 60Hz production queue/storage to loopback; excludes full daemon and Android'
    persist_report(args.output / 'metadata.json', info)
    if args.build_only:
        return
    measure(args.output, binary)


def measure(output, binary):
    rows = []
    for repeat, workers in C.order():
        result = subprocess.check_output([str(binary), str(workers)], text=True, timeout=20)
        row = dict(json.loads(result), repeat=repeat)
        rows.append(row)
        persist_report(output / 'results.json', rows)
        print('runtime', repeat, workers, flush=True)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--build-only', action='store_true')
    args = parser.parse_args()
    if (args.output / 'metadata.json').exists():
        if not args.build_only:
            measure(args.output, args.output / 'build/target/release/blent-runtime-ramp')
    else:
        run(args)
