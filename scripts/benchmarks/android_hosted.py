#!/usr/bin/env python3
"""Run the hosted Android JVM tunnel or connection-idle measurements."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import subprocess
import sys

import profile_process

ROOT = Path(__file__).resolve().parents[2]
BENCHMARKS = ROOT / 'scripts/benchmarks'
HOSTED_INIT = BENCHMARKS / 'android-hosted/benchmark.init.gradle'
TASKS = {'tls-large-control': 'largeFrameControl', 'tls-large-sham': 'largeFrameControl',
         'tls-write': 'tunnelHandoffBenchmark', 'local-write': 'localHandoffBenchmark',
         'tls-read': 'tunnelReadBenchmark', 'mux-allocation': 'connectionAllocationBenchmark',
         'producer-allocation': 'producerAllocationBenchmark'}
SCOPES = {
    'tls-large-sham': 'Hosted persistent TLS, both labels use the same disabled writer; block-order control',
    'tls-large-control': 'Hosted persistent TLS connection, same retained writers, counterbalanced 64 KiB blocks; Android ART unmeasured',
    'tls-write': 'Hosted Linux JDK loopback TLS 1.3; production framing/native I/O; production gather limits 0/16384; not Android native or full reactor',
    'local-write': 'Hosted Linux JDK plaintext loopback TCP; production local consumer versus direct native transaction; not Android LocalSocket or full reactor',
    'tls-read': 'Hosted Linux JDK TLS receive; production exact framing versus benchmark 16-KiB read-ahead feeding the same reader; not Android native or full reactor',
    'mux-allocation': 'Hosted JDK current production mux idle/data scheduling allocation and CPU; no native I/O or Android ART acceptance',
    'producer-allocation': 'Hosted JDK current production local producer; synchronous synthetic native completion and immediate endpoint release; not full reactor or Android ART',
}


def domain(kind):
    if kind in ('tls-large-control', 'tls-large-sham'):
        return dict(warmup_trials=16, measured_trials=48, frames_per_trial=60, payload_bytes=[65536], rates=[0, 60])
    if kind == 'mux-allocation':
        return dict(warmup_trials=4, measured_trials=10, iterations_per_trial=200000, modes=['idle', 'data'])
    if kind == 'producer-allocation':
        return dict(warmup_trials=8, measured_trials=20, iterations_per_trial=1024, payload_bytes=[64, 4096, 16384, 65536])
    return dict(warmup_trials=16, measured_trials=48, frames_per_trial=60,
                payload_bytes=[64, 4096, 16384, 65536], rates=[0, 60])


def inputs(interop):
    paths = list((ROOT / ('android/app/src' if interop else 'android/app/src/main/java')).rglob('*.kt'))
    for folder in ('android-tunnel', 'android-connection-idle', 'android-hosted'):
        paths.extend(path for path in (BENCHMARKS / folder).rglob('*')
                     if path.suffix in ('.kt', '.py', '.gradle'))
    paths.extend((ROOT / 'testdata/connection-tls').glob('*'))
    paths.extend(ROOT / name for name in (
        'android/app/build.gradle.kts', 'android/build.gradle.kts', 'android/settings.gradle.kts',
        'android/gradle.properties', 'android/gradle/wrapper/gradle-wrapper.properties',
        'scripts/benchmarks/android_hosted.py', 'scripts/benchmarks/profile_process.py',
    ))
    if interop:
        paths.extend((ROOT / 'scripts/coverage/android.init.gradle',
                      ROOT / 'scripts/tests/test_secure_connection_interop.py'))
    return {str(path.relative_to(ROOT)): hashlib.sha256(path.read_bytes()).hexdigest() for path in sorted(paths)}


def command(output, task, properties, interop):
    arguments = [str(ROOT / 'android/gradlew'), '-p', str(ROOT / 'android'), '--offline', '--no-daemon']
    if interop:
        arguments.extend(('--max-workers=2', '-I', str(ROOT / 'scripts/coverage/android.init.gradle')))
    arguments.extend(('-I', str(HOSTED_INIT), ':app:' + task, '-PblentHostedOutput=' + str(output / 'results.json')))
    arguments.extend(f'-P{key}={value}' for key, value in properties.items())
    return arguments


def run(output, arguments, original, interop):
    logfile = output / 'run.log'
    if interop:
        sys.path.insert(0, str(ROOT / 'scripts/tests'))
        from test_secure_connection_interop import SecureConnectionInteropTest
        SecureConnectionInteropTest().command(arguments, dict(os.environ), logfile)
    else:
        status = profile_process.logged(arguments, dict(os.environ), logfile, ROOT)
        if status != 0:
            raise RuntimeError(f'Benchmark failed ({status}); retained {logfile}')
    if inputs(interop) != original:
        raise RuntimeError('Benchmark source inputs changed')


def trial_count(output, expected, report_key=None):
    rows = json.loads((output / 'results.json').read_text())
    if report_key is not None:
        rows = rows[report_key]
    if len(rows) != expected:
        raise RuntimeError(f'Incomplete {expected}-trial domain')
    return len(rows)


def revision():
    return subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=ROOT, text=True).strip()


def tunnel(args):
    output = args.output.resolve()
    output.mkdir(parents=True)
    before = inputs(False)
    trial_domain = domain(args.kind)
    metadata = dict(source_sha256=before, parent_commit=revision(),
        platform=platform.platform(), java=subprocess.run(['java', '-version'], capture_output=True, text=True, check=True).stderr,
        domain=trial_domain, kind=args.kind, peer_gather_bytes=args.peer_gather_bytes, scope=SCOPES[args.kind])
    (output / 'metadata.json').write_text(json.dumps(metadata, indent=2) + '\n')
    properties = dict(blentPeerGatherBytes=args.peer_gather_bytes,
                      blentLargeSham=str(args.kind == 'tls-large-sham').lower())
    run(output, command(output, TASKS[args.kind], properties, False), before, False)
    expected = trial_domain['warmup_trials'] + trial_domain['measured_trials']
    trials = trial_count(output, expected)
    (output / 'complete.json').write_text(json.dumps(dict(trials=trials, unchanged_inputs=True)) + '\n')
    print(output / 'results.json')


def connection_idle(args):
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=True)
    before = inputs(True)
    (output / 'sources.json').write_text(json.dumps(before, indent=2) + '\n')
    (output / 'revision.txt').write_text(revision() + '\n')
    entry = 'ConnectionIdleBenchmarkKt'
    if args.allocations:
        entry = 'DeadlineAllocationBenchmarkKt'
    if args.active:
        entry = 'ActiveAllocationBenchmarkKt'
    properties = dict(blentIdleMain='com.blent.connection.' + entry)
    run(output, command(output, 'connectionIdleBenchmark', properties, True), before, True)
    if args.active:
        trial_count(output, 12, 'trials')
    print(output / 'results.json')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    modes = parser.add_subparsers(dest='suite', required=True)
    tunnel_parser = modes.add_parser('tunnel')
    tunnel_parser.add_argument('output', type=Path)
    tunnel_parser.add_argument('--kind', choices=tuple(TASKS), default='tls-write')
    tunnel_parser.add_argument('--peer-gather-bytes', type=int, choices=(0, 16384), default=0)
    tunnel_parser.set_defaults(execute=tunnel)
    idle_parser = modes.add_parser('connection-idle')
    idle_parser.add_argument('output', type=Path)
    idle_modes = idle_parser.add_mutually_exclusive_group()
    idle_modes.add_argument('--allocations', action='store_true')
    idle_modes.add_argument('--active', action='store_true')
    idle_parser.set_defaults(execute=connection_idle)
    options = parser.parse_args()
    options.execute(options)


if __name__ == '__main__':
    main()
