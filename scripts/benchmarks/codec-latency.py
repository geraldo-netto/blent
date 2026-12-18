#!/usr/bin/env python3
"""T400: paced raw-input admission to stock FFmpeg framecrc packet delivery."""
import codec_host as HOST
import argparse
from codec_artifacts import completed_selections, document, require_quality_match
import json
from pathlib import Path
import profile_process as owned
from codec_latency import trial


def planned(selections, trials, encoders, scenes):
    if trials < 1:
        raise ValueError('at least one trial is required')
    rows = [item for item in selections if not encoders or item['encoder'] in encoders]
    if not rows:
        raise ValueError('no matching encoders in selection')
    for item in rows:
        require_quality_match(item)
        if item['scene'] not in scenes:
            raise ValueError(f'Unknown corpus scene {item["scene"]} for {item["encoder"]}')
    return rows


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
    selection, selection_hash = document(args.selection)
    scenes = {scene['scene']: scene for scene in meta['scenes']}
    selected = planned(completed_selections(selection), args.trials, args.encoder, scenes)
    args.output.mkdir()
    (args.output / 'metadata.json').write_text(json.dumps(dict(corpus=meta, selection_sha256=selection_hash, ffmpeg=owned.output(['ffmpeg', '-version']).decode(),
        boundary='scheduled in-memory NV12 write start to stdout framecrc packet line; includes pipe/muxer/checksum costs',
        trials=args.trials, encoders=args.encoder, async_depth=args.async_depth), indent=2) + '\n')
    for number in range(args.trials):
        order = selected if number % 2 == 0 else list(reversed(selected))
        for item in order:
            trial(args, meta, item, number)


if __name__ == '__main__':
    main()
