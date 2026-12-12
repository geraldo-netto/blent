#!/usr/bin/env python3
"""T400: synthetic RGB desktop/text/pen pictures converted once to capture NV12."""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess
from PIL import ImageFont
from codec_corpus import FPS, HEIGHT, WIDTH, corpus, desktop


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--font', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--frames', type=int, default=240)
    args = parser.parse_args()
    if not 60 <= args.frames <= 300:
        parser.error('frames must be 60..300')
    args.output.mkdir()
    base = desktop(ImageFont.truetype(str(args.font), 18))
    rows = [corpus(scene, args, base) for scene in ['text', 'pen', 'motion']]
    metadata = dict(width=WIDTH, height=HEIGHT, fps=FPS, frames=args.frames, pixel_format='nv12',
                    font=str(args.font), font_sha256=hashlib.sha256(args.font.read_bytes()).hexdigest(),
                    ffmpeg=subprocess.check_output(['ffmpeg', '-version'], text=True), scenes=rows)
    (args.output / 'metadata.json').write_text(json.dumps(metadata, indent=2) + '\n')
    for row in rows:
        print(row['scene'], row['sha256'], flush=True)


if __name__ == '__main__':
    main()
