#!/usr/bin/env python3
"""T418 matched conversion/encode/USB/render-callback-ACK replay, not optical latency."""
import argparse
from pathlib import Path
from android_device import Device
from shared_usb import PACKAGE, one, validate_bounds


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
