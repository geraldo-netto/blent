#!/usr/bin/env python3
"""T479: keep decoder-only and combined USB clock boundaries separate."""
import argparse
import json
from pathlib import Path
from summarize_profile_selection import aggregate, decoder, usb


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--decoder', type=Path, required=True)
    parser.add_argument('--usb', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    decoder_rows, usb_rows = decoder(args.decoder), usb(args.usb)
    result = dict(decoder_trials=decoder_rows, usb_phases=usb_rows,
                  decoder_summary=aggregate(decoder_rows, ['scene', 'rate'], 'feed_to_release_ms'),
                  usb_summary=aggregate(usb_rows, ['scene', 'rate', 'encoder'], 'raw_write_to_ack_ms'))
    args.output.write_text(json.dumps(result, indent=2) + '\n')


if __name__ == '__main__':
    main()
