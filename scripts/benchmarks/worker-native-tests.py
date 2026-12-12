#!/usr/bin/env python3
"""Permanent T809 disposable-device acceptance. No downloads or production app changes."""
import argparse
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import time
from android_device import Device
import probe_install

PACKAGE = 'com.blent.workertest'
RECEIVER = PACKAGE + '/com.blent.WorkerAcceptanceReceiver'


def verified_build(project):
    provenance = project / 'worker-provenance.json'
    metadata = json.loads(provenance.read_text())
    apk = project / 'android/app/build/outputs/apk/debug/app-debug.apk'
    if metadata['package'] != PACKAGE:
        raise ValueError('worker provenance identifies a different package')
    with apk.open('rb') as binary:
        digest = hashlib.file_digest(binary, 'sha256').hexdigest()
    if digest != metadata['apk_sha256']:
        raise ValueError('worker APK digest differs from provenance')
    return apk, provenance, digest


def live_processes(device):
    processes = device.capture('shell', 'ps', '-A', stderr=subprocess.DEVNULL).splitlines()[1:]
    names = (line.split()[-1] for line in processes if line.strip())
    return [name for name in names if name.split(':', 1)[0] == PACKAGE]


def await_report(device, name, accepts=None):
    return device.wait_json(PACKAGE, 'files/' + name, seconds=30, interval=.2, accepts=accepts,
                            partial=True, timeout=30, message='Native worker acceptance deadline: ' + name)


def check_worker_report(result):
    if 'error' in result:
        raise RuntimeError(result['error'])
    if len({row['pid'] for row in result['workers']}) != 4:
        raise RuntimeError('Expected four distinct resource workers')
    if not result['cleanup_hang_contained'] or not result['worker_death_observed']:
        raise RuntimeError('Missing cleanup containment or exact worker-death evidence')
    if result['held_owner_stop_ns'] >= 4_000_000_000 or result['sibling_heartbeats'] <= 0:
        raise RuntimeError('Held worker stop exceeded its bound or interrupted a sibling')
    if result['native_metadata']['width'] != 640:
        raise RuntimeError('Native metadata differs from the requested width')


def save(path, result):
    path.write_text(json.dumps(result, indent=2) + '\n')


def production_trials(device, output):
    for trial in range(2):
        run_id = f'production-{trial}'
        device.capture('shell', 'am', 'force-stop', PACKAGE)
        device.capture('shell', 'am', 'broadcast', '-n', RECEIVER, '--es', 'run_id', run_id)
        result = await_report(device, 'workers.json', lambda row: row.get('run_id') == run_id)
        check_worker_report(result)
        save(output / (run_id + '.json'), result)
        # Only the controller may remain. Each idle resource process must exit.
        if set(live_processes(device)) - {PACKAGE}:
            raise RuntimeError('Resource workers survived the trial')


def owner_death_trial(device, output):
    device.capture('shell', 'run-as', PACKAGE, 'rm', '-f', 'files/owner-death.json')
    device.capture('shell', 'am', 'broadcast', '-n', RECEIVER, '--ez', 'owner_death', 'true')
    result = await_report(device, 'owner-death.json')
    deadline = time.monotonic() + 5
    while live_processes(device) and time.monotonic() < deadline:
        time.sleep(.2)
    if live_processes(device):
        raise RuntimeError('Workers survived their owner')
    result['all_processes_exited'] = True
    save(output / 'owner-death.json', result)


def death_link_trial(device, output):
    run_id = 't1906'
    device.capture('shell', 'am', 'broadcast', '--async', '-n', RECEIVER, '--es', 'scenario', 'death-link',
                   '--es', 'run_id', run_id)
    matches = lambda row: row.get('run_id') == run_id
    ready = await_report(device, 'death-link-ready.json', matches)
    name = PACKAGE + ':camera'
    if ready['process_name'] != name:
        raise RuntimeError('Death-link probe exposed an unrelated worker')
    pid = int(device.capture('shell', 'pidof', name).strip())
    if pid <= 1 or pid == ready['controller_pid']:
        raise RuntimeError('Death-link probe did not identify a separate camera worker')
    device.capture('shell', 'run-as', PACKAGE, 'kill', '-KILL', str(pid))
    result = await_report(device, 'death-link.json', matches)
    if 'error' in result:
        raise RuntimeError(result['error'])
    check_death_link_report(result, pid)
    save(output / 'death-link.json', dict(result, original_pid=pid))
    print('T1906 native Binder death-link retirement and replacement passed')


def check_death_link_report(result, original_pid):
    expected = ['native_link_registered', 'binder_died', 'retirement_waiting', 'link_returned',
                'unbound', 'unlinked', 'retired', 'replacement_requested', 'replacement_started']
    events = result['events']
    if [row['event'] for row in events] != expected:
        raise RuntimeError(f'Unexpected Binder death-link ordering: {events}')
    times = [row['ns'] for row in events]
    if times != sorted(set(times)) or len({original_pid, result['controller_pid'], result['replacement_pid']}) != 3:
        raise RuntimeError(f'Invalid native worker times or process identities: {result}')


REPLACEMENT_MEDIA = ('DISPLAY', 'CAMERA', 'AUDIO')
REPLACEMENT_CASES = {
    'HELD_RETIREMENT': ('original_retirement_held', 'original_retirement_released', 'original_binder_died'),
    'DELAYED_CONTROL': ('original_control_held', 'original_binder_died', 'original_control_still_held',
                        'original_control_returned'),
    'WORKER_LOSS': ('original_worker_loss_requested', 'original_binder_died'),
}


def check_replacement_report(result, medium, case):
    if (result['medium'], result['scenario']) != (medium, case):
        raise RuntimeError(f'Replacement observation belongs to another request: {result}')
    if len({result['controller_pid'], result['original_pid'], result['replacement_pid']}) != 3:
        raise RuntimeError(f'Replacement reused an original process identity: {result}')
    expected = ('original_socket_accepted', 'original_connected', 'replacement_requested', *REPLACEMENT_CASES[case],
                'original_unbound', 'original_retired', 'replacement_bound_requested',
                'replacement_socket_accepted', 'replacement_connected')
    events = result['events']
    if tuple(row['event'] for row in events) != expected:
        raise RuntimeError(f'Unexpected replacement ordering: {events}')
    times = {row['event']: row['ns'] for row in events}
    if list(times.values()) != sorted(set(times.values())):
        raise RuntimeError(f'Invalid replacement timestamps: {events}')
    return dict(replacement_to_connected_ns=times['replacement_connected'] - times['replacement_requested'],
                retirement_ns=times['original_retired'] - times['replacement_requested'],
                bind_to_connected_ns=times['replacement_connected'] - times['replacement_bound_requested'])


def replacement_trial(device, output, medium, case, number):
    run_id = f'{medium.lower()}-{case.lower()}-{number}'
    device.capture('shell', 'am', 'force-stop', PACKAGE)
    device.capture('shell', 'am', 'broadcast', '--async', '-n', RECEIVER, '--es', 'scenario', 'replacement',
                   '--es', 'medium', medium, '--es', 'case', case, '--es', 'run_id', run_id)
    result = await_report(device, 'replacement.json', lambda row: row.get('run_id') == run_id)
    save(output / (run_id + '.json'), result)
    if 'error' in result:
        raise RuntimeError(result['error'])
    return dict(run_id=run_id, medium=medium, scenario=case, **check_replacement_report(result, medium, case))


def replacement_trials(device, output, repeats):
    summary = []
    for number in range(repeats):
        for medium in REPLACEMENT_MEDIA:
            for case in REPLACEMENT_CASES:
                row = replacement_trial(device, output, medium, case, number)
                summary.append(row)
                print(row['run_id'], 'connected and retired', flush=True)
    save(output / 'summary.json', summary)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--adb', type=Path, required=True)
    parser.add_argument('--serial', required=True)
    parser.add_argument('--project', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--scenario', choices=('t809', 'death-link', 'replacement'), default='t809')
    parser.add_argument('--repeats', type=int, choices=range(1, 6), default=3)
    args = parser.parse_args()
    apk, provenance, digest = verified_build(args.project)
    args.output.mkdir(parents=True, exist_ok=False)
    device = Device(args.serial, executable=args.adb)
    with probe_install.interruptible(), probe_install.probe(args.serial, PACKAGE, apk, args.adb):
        if device.apk_sha256(PACKAGE) != digest:
            raise ValueError('installed worker APK differs from provenance')
        if args.scenario == 'death-link':
            death_link_trial(device, args.output)
        elif args.scenario == 'replacement':
            replacement_trials(device, args.output, args.repeats)
        else:
            production_trials(device, args.output)
            owner_death_trial(device, args.output)
            print('T809 native worker death, hang, reconnect, handle, metadata and parent-loss tests passed')
        shutil.copy2(provenance, args.output / 'provenance.json')


if __name__ == '__main__':
    main()
