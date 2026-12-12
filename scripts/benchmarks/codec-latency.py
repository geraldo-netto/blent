#!/usr/bin/env python3
"""T400: paced raw-input admission to stock FFmpeg framecrc packet delivery."""
import codec_host as HOST
import argparse
import hashlib
import json
from pathlib import Path
import profile_process as owned
from codec_latency import trial


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--corpus', type=Path, required=True)
    parser.add_argument('--selection', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--trials', type=int, default=3)
    parser.add_argument('--encoder', action='append', choices=HOST.ENCODERS)
    parser.add_argument('--async-depth', type=int, choices=[1, 2, 4])
    parser.add_argument('--vaapi-device', default='/dev/dri/renderD128')
    args = parser.parse_args()
    meta = json.loads((args.corpus / 'metadata.json').read_text())
    selected = json.loads(args.selection.read_text())['selections']
    if args.encoder:
        selected = [item for item in selected if item['encoder'] in args.encoder]
    args.output.mkdir()
    (args.output / 'metadata.json').write_text(json.dumps(dict(corpus=meta, selection_sha256=
        hashlib.sha256(args.selection.read_bytes()).hexdigest(), ffmpeg=owned.output(['ffmpeg', '-version']).decode(),
        boundary='scheduled in-memory NV12 write start to stdout framecrc packet line; includes pipe/muxer/checksum costs',
        trials=args.trials, encoders=args.encoder, async_depth=args.async_depth), indent=2) + '\n')
    scenes = {scene['scene']: scene for scene in meta['scenes']}
    for number in range(args.trials):
        order = selected if number % 2 == 0 else list(reversed(selected))
        for item in order:
            if item['selected_quantizer'] is None:
                raise ValueError(f'No quality match for {item["encoder"]}')
            trial(args, meta, scenes[item['scene']], item, number)


if __name__ == '__main__':
    main()
