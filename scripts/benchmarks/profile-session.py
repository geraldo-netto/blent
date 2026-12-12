#!/usr/bin/env python3
"""Run a workload with one temporary, identity-checked benchmark APK."""
import argparse
from pathlib import Path
import probe_install


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--serial', required=True)
    parser.add_argument('--package', choices=sorted(probe_install.PACKAGES), required=True)
    parser.add_argument('--apk', type=Path, required=True)
    parser.add_argument('command', nargs=argparse.REMAINDER)
    args = parser.parse_args()
    command = args.command[1:] if args.command[:1] == ['--'] else args.command
    if not command:
        parser.error('supply a workload command after --')
    with probe_install.interruptible(), probe_install.probe(args.serial, args.package, args.apk):
        probe_install.run_workload(command)


if __name__ == '__main__':
    main()
