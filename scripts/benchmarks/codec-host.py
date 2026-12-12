#!/usr/bin/env python3
"""T400: stock encoder throughput/quality on pinned capture-format NV12 files."""
import argparse
import json
from pathlib import Path
import subprocess
from codec_host import ENCODERS, trial


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--corpus', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--encoder', choices=ENCODERS, action='append')
    parser.add_argument('--quality', type=int, action='append')
    parser.add_argument('--vaapi-device', default='/dev/dri/renderD128', help='Explicit lab device; not a production default')
    args = parser.parse_args()
    meta = json.loads((args.corpus / 'metadata.json').read_text())
    if (meta['width'], meta['height'], meta['pixel_format']) != (1280, 800, 'nv12'):
        parser.error('quality crop is defined for the 1280x800 NV12 corpus')
    args.output.mkdir()
    (args.output / 'metadata.json').write_text(json.dumps(dict(corpus=meta, encoders=args.encoder or ENCODERS,
        quantizers=args.quality or [18, 26, 34], ffmpeg=subprocess.check_output(['ffmpeg', '-version'], text=True)), indent=2) + '\n')
    for scene in meta['scenes']:
        for encoder in args.encoder or ENCODERS:
            for quantizer in args.quality or [18, 26, 34]:
                trial(args, meta, scene, encoder, quantizer)


if __name__ == '__main__':
    main()
