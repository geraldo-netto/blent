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


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--adb', type=Path, required=True)
    parser.add_argument('--serial', required=True)
    parser.add_argument('--project', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    apk, provenance, digest = verified_build(args.project)
    args.output.mkdir(parents=True, exist_ok=False)
    device = Device(args.serial, executable=args.adb)
    with probe_install.interruptible(), probe_install.probe(args.serial, PACKAGE, apk, args.adb):
        if device.apk_sha256(PACKAGE) != digest:
            raise ValueError('installed worker APK differs from provenance')
        production_trials(device, args.output)
        owner_death_trial(device, args.output)
        shutil.copy2(provenance, args.output / 'provenance.json')
        print('T809 native worker death, hang, reconnect, handle, metadata and parent-loss tests passed')


if __name__ == '__main__':
    main()
