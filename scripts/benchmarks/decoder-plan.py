#!/usr/bin/env python3
"""Run an explicit decoder experiment plan, aborting on interruption or failure."""
import argparse
from pathlib import Path
from decoder_plan import run


def main():
    import probe_install
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--serial', required=True)
    parser.add_argument('--plan', type=Path, required=True)
    parser.add_argument('--provenance', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--apk', type=Path, required=True)
    args = parser.parse_args()
    with probe_install.interruptible():
        run(args, lambda package: probe_install.probe(args.serial, package, args.apk))


if __name__ == '__main__':
    main()
