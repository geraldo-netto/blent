#!/usr/bin/env python3
"""Generate a stock-FFmpeg Annex-B fixture for the separate Android decoder replay."""
import argparse
from pathlib import Path
from decoder_fixture import generate


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--scene', choices=['motion', 'static'], required=True)
    args = parser.parse_args()
    generate(args)


if __name__ == '__main__':
    main()
