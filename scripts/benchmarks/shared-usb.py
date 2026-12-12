#!/usr/bin/env python3
"""T418 matched conversion/encode/USB/render-callback-ACK replay, not optical latency."""
import argparse
import json
from pathlib import Path
import subprocess
import time
from android_device import Device
from profile_usb_wire import replay_session

PACKAGE = 'com.blent.decoderbench.candidate'
CHOICE = dict(name='c2.unisoc.avc.decoder', stream=dict(codec='h264', profile='baseline', level=50, depth=8),
              low_latency=False, operating_rate=120)


def one(device, args, repeat, mode):
    prefix = args.output / f'{repeat}-{mode}'
    metadata = dict(width=1280, height=800, fps=60, mime='video/avc',
                    selection=dict(decoder_protocol=2, decoder_selection=CHOICE))
    with replay_session(device, PACKAGE, metadata, prefix.parent, accept_timeout=10, io_timeout=10,
                        launch_name=prefix.with_suffix('.launch').name) as (connection, acks):
        acks.wait_ready(1)
        command = [str(args.directory / 'target/release/blent-shared-encode-bench'),
            str(args.directory / 'producer'), mode, '1280', '800', str(args.frames),
            str(args.workers), str(prefix.with_suffix('.h264')), str(connection.fileno())]
        with prefix.with_suffix('.log').open('w') as log:
            output = subprocess.check_output(command, pass_fds=(connection.fileno(),),
                stderr=log, text=True, timeout=25)
        time.sleep(1)
        host = json.loads(output)
        android = json.loads(device.capture('shell', 'run-as', PACKAGE, 'cat', 'files/result.json'))
        result = dict(repeat=repeat, mode=mode, host=host, acks=acks.rows, setups=acks.ready,
                      android=android, error=acks.failure)
        prefix.with_suffix('.json').write_text(json.dumps(result, indent=2) + '\n')
        measured = {row['sequence'] + 1 for row in host['frames']}
        received = {row['sequence'] for row in acks.rows}
        if not measured.issubset(received):
            raise RuntimeError('missing ACK for measured frame')
        if not android.get('completed') or acks.failure:
            raise RuntimeError(f'Incomplete replay: {android.get("error", acks.failure)}')
    print(repeat, mode, len(acks.rows), 'ACKs', flush=True)


def validate_bounds(args):
    return 1 <= args.frames <= 600 and 1 <= args.workers <= 128 and 1 <= args.repeats <= 10


def main():
    import probe_install
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--serial', required=True)
    parser.add_argument('--directory', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--frames', type=int, default=240)
    parser.add_argument('--workers', type=int, default=30)
    parser.add_argument('--repeats', type=int, default=5)
    parser.add_argument('--apk', type=Path, required=True)
    args = parser.parse_args()
    if not validate_bounds(args):
        parser.error('bounded frame, worker and repeat counts required')
    with probe_install.interruptible(), probe_install.probe(args.serial, PACKAGE, args.apk):
        run(args)


def run(args):
    device = Device(args.serial, timeout=15)
    args.output.mkdir()
    device.require_foreground()
    before = device.capture('reverse', '--list')
    (args.output / 'routes-before.txt').write_text(before)
    try:
        for repeat in range(args.repeats):
            for mode in (['fifo', 'shared'] if repeat % 2 == 0 else ['shared', 'fifo']):
                one(device, args, repeat, mode)
    finally:
        # No force-stop of Blent, power key, lock action, ADB reset or display detach.
        after = device.capture('reverse', '--list')
        (args.output / 'routes-after.txt').write_text(after)
        if after != before:
            raise RuntimeError('ADB routes changed during replay')


if __name__ == '__main__':
    main()
