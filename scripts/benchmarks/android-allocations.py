#!/usr/bin/env python3
"""Run bounded ART packet or connection workloads in the Blent profile APK."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import time

from benchmark_stats import distribution
import probe_install
from android_device import Device, PROFILE_PACKAGE as PACKAGE


CONNECTION_RECEIVER = PACKAGE + '/com.blent.ConnectionAllocationProfileReceiver'
CONNECTION_ACTION = 'com.blent.PROFILE_CONNECTION_ALLOCATIONS'
CONNECTION_PROCESS = PACKAGE + ':connection_profile'
CONNECTION_RESULT = 'files/connection-allocations.json'
CONNECTION_EXCHANGES = 256
CONNECTION_COUNTS = dict(
    started_transports=1, retired_transports=1, capability_records=1,
    offers=CONNECTION_EXCHANGES, unavailable_results=CONNECTION_EXCHANGES,
    revokes=CONNECTION_EXCHANGES, revoked_results=CONNECTION_EXCHANGES,
    closing_events=CONNECTION_EXCHANGES, retired_events=CONNECTION_EXCHANGES,
)


def difference(before, after, key):
    # Missing, histogram-shaped or reset counters are unknown, never zero.
    left, right = before.get(key, ''), after.get(key, '')
    if not str(left).isdigit() or not str(right).isdigit():
        return None
    return int(right) - int(left) if int(right) >= int(left) else None


def summarize(row):
    before, after = row['before'], row['after']
    settled = row['settled_after']
    return dict(name=row['name'], packets=row['packets'], elapsed_ns=row['elapsed_ns'],
        storage_replacements=row.get('storage_replacements'), retained_capacity=row.get('retained_capacity'),
        allocated_bytes=difference(before, settled, 'art.gc.bytes-allocated'),
        workload_gc_count=difference(before, after, 'art.gc.gc-count'),
        workload_gc_time_ms=difference(before, after, 'art.gc.gc-time'),
        workload_blocking_gc_time_ms=difference(before, after, 'art.gc.blocking-gc-time'),
        boundary_gc_count=difference(after, settled, 'art.gc.gc-count'))


def run(args):
    args.output.mkdir()
    device = Device(args.serial, timeout=20)
    metadata = dict(fingerprint=device.fingerprint(), apk=device.apk_sha256(PACKAGE), trials=args.trials)
    (args.output / 'metadata.json').write_text(json.dumps(metadata, indent=2) + '\n')
    rows = []
    for trial in range(args.trials):
        device.capture('shell', 'am', 'force-stop', PACKAGE)
        device.capture('shell', 'run-as', PACKAGE, 'rm', '-f', 'files/allocations.json')
        device.capture('shell', 'am', 'start', '-W', '-n', PACKAGE + '/com.blent.AllocationProfileActivity')
        data = device.wait_json(PACKAGE, 'files/allocations.json', seconds=60, interval=.5,
                                message='allocation workload did not complete within 60 seconds')
        if 'error' in data:
            raise RuntimeError(data['error'])
        (args.output / f'{trial}.json').write_text(json.dumps(data, indent=2) + '\n')
        pid = device.capture('shell', 'pidof', PACKAGE).strip()
        (args.output / f'{trial}-logcat.txt').write_text(device.capture('logcat', '-d', '--pid=' + pid))
        rows.append(dict(trial=trial, source=data['source'], workloads=[summarize(row) for row in data['workloads']]))
        print('trial', trial, 'complete', flush=True)
    (args.output / 'summary.json').write_text(json.dumps(rows, indent=2) + '\n')


def connection_pid(device):
    result = device.run('shell', 'pidof', CONNECTION_PROCESS, check=False,
                        capture_output=True, text=True)
    if result.returncode == 1 and not result.stdout.strip() and not result.stderr.strip():
        return None
    result.check_returncode()
    value = result.stdout.strip()
    if not re.fullmatch('[1-9][0-9]*', value):
        raise RuntimeError('expected one connection profile process')
    return int(value)


def retire_profile_process(device):
    device.capture('shell', 'am', 'force-stop', PACKAGE)
    deadline = time.monotonic() + 5
    while connection_pid(device) is not None:
        if time.monotonic() >= deadline:
            raise TimeoutError('connection profile process survived force-stop')
        time.sleep(.05)


def connection_counts(row):
    if row['native_transport_retired'] is not True or row['peer_thread_retired'] is not True:
        raise RuntimeError('connection workload did not prove original transport and peer retirement')
    counts = row['counts']
    if any(counts[key] != expected for key, expected in CONNECTION_COUNTS.items()):
        raise RuntimeError('connection workload counts do not match the admitted domain')
    if row['packets'] != counts['sent_wire_frames'] + counts['received_wire_frames']:
        raise RuntimeError('connection wire-frame counts disagree')
    return counts


def validate_connection_identity(data, observed_pid):
    if 'error' in data:
        raise RuntimeError(data['error'])
    if observed_pid is None or data['pid'] != observed_pid or data['process_started_ms'] <= 0:
        raise RuntimeError('connection result came from a different process')
    if not re.fullmatch('[a-f0-9]{64}:profile', data['source']):
        raise RuntimeError('invalid connection profile source identity')


def connection_summary(data, observed_pid):
    validate_connection_identity(data, observed_pid)
    row = data['workload']
    counts = connection_counts(row)
    memory = row['memory_settled']
    return dict(summarize(row), source=data['source'], pid=observed_pid,
                process_started_ms=data['process_started_ms'], counts=counts,
                startup_ns=row['startup_ns'], retirement_ns=row['retirement_ns'],
                retained_java_heap_bytes=memory['java_heap_used_bytes'],
                retained_native_heap_bytes=memory['native_heap_allocated_bytes'],
                retained_rss_kib=memory['rss_kib'], peak_rss_kib=memory['rss_high_water_kib'],
                native_transport_retired=True, peer_thread_retired=True)


FLOW_COUNTS = dict(samples=256, accepted_bytes=339904, refusals=512, native_reads=257)


def flow_summary(data, observed_pid):
    validate_connection_identity(data, observed_pid)
    row = data['flow']
    if row['cancellation_retired'] is not True:
        raise RuntimeError('flow workload did not retire the original pending native read')
    counts = {key: row[key] for key in FLOW_COUNTS}
    if counts != FLOW_COUNTS or row['wait_calls'] < 1:
        raise RuntimeError('flow workload did not match its sample or pressure domain')
    memory = row['memory_settled']
    return dict(summarize(dict(row, name='connection-local-flow', packets=row['samples'])),
                source=data['source'], pid=observed_pid, process_started_ms=data['process_started_ms'],
                counts=counts, startup_ns=None, retirement_ns=row['retirement_ns'], wait_calls=row['wait_calls'],
                retained_java_heap_bytes=memory['java_heap_used_bytes'],
                retained_native_heap_bytes=memory['native_heap_allocated_bytes'],
                retained_rss_kib=memory['rss_kib'], peak_rss_kib=memory['rss_high_water_kib'],
                native_transport_retired=True)


def connection_trial(device, output, trial, flow=False):
    device.capture('shell', 'run-as', PACKAGE, 'rm', '-f', CONNECTION_RESULT)
    try:
        extras = ('--ez', 'flow', 'true') if flow else ()
        trigger = device.capture('shell', 'am', 'broadcast', '--include-stopped-packages',
                                 '-a', CONNECTION_ACTION, '-n', CONNECTION_RECEIVER, *extras)
        (output / f'{trial}-launch.txt').write_text(trigger)
        if 'Broadcast completed: result=-1' not in trigger.splitlines():
            raise RuntimeError(f'connection profile broadcast did not settle: {trigger}')
        data = device.wait_json(PACKAGE, CONNECTION_RESULT, seconds=60, interval=.25,
                                message='connection workload did not complete within 60 seconds')
        (output / f'{trial}.json').write_text(json.dumps(data, indent=2) + '\n')
        summarize_trial = flow_summary if flow else connection_summary
        summary = summarize_trial(data, connection_pid(device))
        (output / f'{trial}-logcat.txt').write_text(
            device.capture('logcat', '-d', f"--pid={summary['pid']}"))
    finally:
        retire_profile_process(device)
    return dict(summary, trial=trial, process_exit_observed=True)


def trial_range(rows, key):
    values = [row[key] for row in rows]
    if any(value is None for value in values):
        return None
    summary = distribution(values)
    return dict(minimum=summary['minimum'], median=summary['median'], maximum=summary['maximum'])


def connection_comparison(rows):
    if len({(row['pid'], row['process_started_ms']) for row in rows}) != len(rows):
        raise RuntimeError('a connection profile process was reused')
    if any(row['source'] != rows[0]['source'] or row['counts'] != rows[0]['counts'] for row in rows):
        raise RuntimeError('connection profile trials differ in build or workload counts')
    keys = ('startup_ns', 'elapsed_ns', 'retirement_ns', 'allocated_bytes', 'workload_gc_count',
            'workload_gc_time_ms', 'workload_blocking_gc_time_ms', 'retained_java_heap_bytes',
            'retained_native_heap_bytes', 'retained_rss_kib', 'peak_rss_kib')
    return dict(trials=len(rows), source=rows[0]['source'], matched_counts=rows[0]['counts'],
                metrics={key: trial_range(rows, key) for key in keys})


def compare_connections(device, args, installed_sha):
    rows = []
    for trial in range(args.trials):
        flow = args.workload == 'connection-flow'
        row = dict(connection_trial(device, args.output, trial, flow), apk=installed_sha)
        rows.append(row)
        print(f"trial {trial + 1}/{args.trials} retired, {row['counts']}", flush=True)
    (args.output / 'summary.json').write_text(json.dumps(rows, indent=2) + '\n')
    comparison = connection_comparison(rows)
    (args.output / 'comparison.json').write_text(json.dumps(comparison, indent=2) + '\n')


def run_connection(args):
    with args.apk.open('rb') as apk:
        expected_sha = hashlib.file_digest(apk, 'sha256').hexdigest()
    args.output.mkdir()
    device = Device(args.serial, timeout=20)
    with probe_install.interruptible(), probe_install.probe(args.serial, PACKAGE, args.apk):
        installed_sha = device.apk_sha256(PACKAGE)
        if expected_sha != installed_sha:
            raise RuntimeError('installed connection profile APK differs from the requested build')
        metadata = dict(fingerprint=device.fingerprint(), apk=installed_sha, serial=args.serial,
                        api=device.capture('shell', 'getprop', 'ro.build.version.sdk').strip(),
                        workload=args.workload, trials=args.trials)
        (args.output / 'metadata.json').write_text(json.dumps(metadata, indent=2) + '\n')
        compare_connections(device, args, installed_sha)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--serial', required=True)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--trials', type=int, choices=range(1, 6), default=3)
    parser.add_argument('--workload', choices=('packets', 'connection', 'connection-flow'), default='packets')
    parser.add_argument('--apk', type=Path, help='profile APK for the connection workload')
    args = parser.parse_args()
    if args.workload != 'packets':
        if args.apk is None or args.trials < 2:
            parser.error('the connection workload requires --apk and at least two trials')
        run_connection(args)
    else:
        if args.apk is not None:
            parser.error('--apk applies to the connection workload')
        run(args)


if __name__ == '__main__':
    main()
