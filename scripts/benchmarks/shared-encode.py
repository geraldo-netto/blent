#!/usr/bin/env python3
"""T418: conversion-to-encoded-packet latency using actual production adapters.

No EVDI attach, Android activity switch, USB, or physical-display claim.
"""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess

from native_benchmark import alternating_order, build_c, build_crate, compiler_version, host_provenance, persist_report, prepare_crate, sha256
import shared_worker_settings as workers

ROOT = Path(__file__).resolve().parents[2]
# Copy the native release adapters verbatim. The production library supplies
# the encoder selection policy. Packet storage fixtures are test-only.
FILES = ['encoder.rs', 'encoder_hardware.rs', 'encoder_frame.rs', 'encoder_shared.rs',
         'encoder_io.rs', 'encoder_fifo.rs', 'raw_memory.rs',
         'raw_socket.rs']


def target_directory(folder):
    return Path(os.environ.get('CARGO_TARGET_DIR', folder / 'target')).resolve()


def scratch_manifest():
    return ('''[package]
name = "blent-shared-encode-bench"
version = "0.0.0"
edition = "2021"
[features]
default = ["inproc-encoder"]
inproc-encoder = []
[dependencies]
anyhow = "1"
libc = "0.2"
serde_json = "1"
tempfile = "3"
tracing = "0.1"
tokio = { version = "1", features = ["full"] }
ffmpeg-next = "9"
blent-config = { path = ''' + json.dumps(str(ROOT / 'common')) + ' }\n' +
        'blent = { path = ' + json.dumps(str(ROOT / 'host')) +
        ', features = ["inproc-encoder"] }\n')


def build(folder):
    prepare_crate(folder, scratch_manifest(), lockfile=ROOT / 'Cargo.lock', exist_ok=True)
    manifest = {'native_measurement.rs': sha256(folder / 'src/native_measurement.rs')}
    for name in FILES:
        data = (ROOT / 'host/src' / name).read_bytes()
        target = folder / 'src' / name
        target.write_bytes(data)
        manifest[name] = sha256(target)
    with (folder / 'src/encoder.rs').open('a') as source:
        source.write((ROOT / 'scripts/benchmarks/shared-encode.rs').read_text())
    modules = ['encoder', 'encoder_io', 'native_measurement', 'raw_memory', 'raw_socket']
    (folder / 'src/main.rs').write_text('\n'.join('mod ' + name + ';' for name in modules) +
        '\nuse blent::config;\nfn main() { encoder::benchmark(&std::env::args().skip(1).collect::<Vec<_>>()).unwrap(); }\n')
    build_crate(folder, 'blent-shared-encode-bench', target=target_directory(folder))
    evdi = ROOT / 'host/evdi'
    sources = [ROOT / 'scripts/benchmarks/shared-encode-producer.c',
               evdi / 'raw_ring.c', evdi / 'conversion.c', evdi / 'cursor_overlay.c']
    build_c(folder / 'producer', sources, flags=['-O3', '-pthread', '-I', str(evdi)])
    persist_report(folder / 'source-hashes.json', manifest)


def run(args):
    binary = target_directory(args.directory) / 'release/blent-shared-encode-bench'
    rows = []
    compiler = compiler_version('rustc').strip() if shutil.which('rustc') else None
    for repeat in range(args.repeats):
        receipts = []
        for mode in alternating_order(['fifo', 'shared'], repeat, forward_on_even=True):
            prefix = args.directory / f'{repeat}-{mode}'
            with prefix.with_suffix('.log').open('w') as log:
                output = subprocess.check_output([str(binary), str(args.directory / 'producer'), mode,
                    '1280', '800', str(args.frames), str(args.conversion_workers),
                    str(args.encoder_workers), str(prefix.with_suffix('.h264'))],
                    stderr=log, text=True, timeout=60)
            row = json.loads(output)
            row['repeat'] = repeat
            persist_report(prefix.with_suffix('.json'), row)
            rows.append(row)
            persist_report(args.output, dict(**host_provenance(), compiler=compiler, trials=rows))
            print(repeat, mode, len(row['frames']), 'frames', flush=True)
            receipts.append(workers.receipt(args, row))
        workers.verify_pair(receipts)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--directory', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--frames', type=int, default=300)
    parser.add_argument('--repeats', type=int, default=5)
    workers.add_options(parser)
    parser.add_argument('--reuse', action='store_true')
    parser.add_argument('--build-only', action='store_true')
    args = parser.parse_args()
    if not (1 <= args.frames <= 600 and 1 <= args.repeats <= 10
            and workers.valid(args)):
        parser.error('bounded positive frame, repeat and worker counts required')
    if not args.reuse:
        build(args.directory)
    if not args.build_only:
        run(args)


if __name__ == '__main__':
    main()
