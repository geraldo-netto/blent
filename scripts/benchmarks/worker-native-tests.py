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

PACKAGE = 'com.blent.workertest'
RECEIVER = PACKAGE + '/com.blent.WorkerAcceptanceReceiver'


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--adb', type=Path, required=True)
    parser.add_argument('--serial', required=True)
    parser.add_argument('--project', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    provenance = args.project / 'worker-provenance.json'
    metadata = json.loads(provenance.read_text())
    apk = args.project / 'android/app/build/outputs/apk/debug/app-debug.apk'
    assert metadata['package'] == PACKAGE
    assert hashlib.sha256(apk.read_bytes()).hexdigest() == metadata['apk_sha256']
    args.output.mkdir(parents=True, exist_ok=False)
    device = Device(args.serial, executable=args.adb)

    def live_processes():
        return [line for line in device.capture('shell', 'ps', '-A', stderr=subprocess.DEVNULL).splitlines() if line.split()[-1].startswith(PACKAGE)]

    import probe_install
    with probe_install.interruptible(), probe_install.probe(args.serial, PACKAGE, apk, args.adb):
        for trial in range(2):
            run_id = 'production-' + str(trial)
            device.capture('shell', 'am', 'force-stop', PACKAGE)
            device.capture('shell', 'am', 'broadcast', '-n', RECEIVER, '--es', 'run_id', run_id)
            result = device.wait_json(PACKAGE, 'files/workers.json', seconds=30, interval=.2,
                                      partial=True, accepts=lambda row: row.get('run_id') == run_id,
                                      timeout=30, message='Native worker acceptance deadline: workers.json')
            assert 'error' not in result, result
            assert len({row['pid'] for row in result['workers']}) == 4
            assert result['cleanup_hang_contained'] and result['worker_death_observed']
            assert result['held_owner_stop_ns'] < 4_000_000_000
            assert result['sibling_heartbeats'] > 0
            assert result['native_metadata']['width'] == 640
            (args.output / (run_id + '.json')).write_text(json.dumps(result, indent=2) + '\n')
            # Only the controller may remain. Each idle resource process must exit.
            assert all(line.split()[-1] == PACKAGE for line in live_processes()), live_processes()
        device.capture('shell', 'run-as', PACKAGE, 'rm', '-f', 'files/owner-death.json')
        device.capture('shell', 'am', 'broadcast', '-n', RECEIVER, '--ez', 'owner_death', 'true')
        result = device.wait_json(PACKAGE, 'files/owner-death.json', seconds=30, interval=.2,
                                  partial=True, timeout=30, message='Native worker acceptance deadline: owner-death.json')
        deadline = time.monotonic() + 5
        while live_processes() and time.monotonic() < deadline:
            time.sleep(.2)
        assert not live_processes(), 'Workers survived their owner'
        result['all_processes_exited'] = True
        (args.output / 'owner-death.json').write_text(json.dumps(result, indent=2) + '\n')
        shutil.copy2(provenance, args.output / 'provenance.json')
        print('T809 native worker death, hang, reconnect, handle, metadata and parent-loss tests passed')


if __name__ == '__main__':
    main()
