#!/usr/bin/env python3
"""T419: RGB error of the matched H.264 controls, including 4:2:0 conversion."""
import argparse
import hashlib
import json
import math
from pathlib import Path
import subprocess
import numpy as np
from codec_artifacts import verify_file

ROW_SAMPLES = 1280 * 3
FRAME_BYTES = ROW_SAMPLES * 800
BLOCK_ROWS = 64


def frame_error(left_rgb, right_rgb, difference, square):
    left = np.frombuffer(left_rgb, np.uint8)
    right = np.frombuffer(right_rgb, np.uint8)
    squared, maximum = 0, 0
    for start in range(0, FRAME_BYTES, difference.size):
        end = min(start + difference.size, FRAME_BYTES)
        delta = difference[:end - start]
        block_square = square[:delta.size]
        np.subtract(left[start:end], right[start:end], dtype=np.int16, out=delta)
        np.abs(delta, out=delta)
        np.square(delta, dtype=np.int32, out=block_square)
        squared += int(block_square.sum(dtype=np.uint64))
        maximum = max(maximum, int(delta.max()))
    return squared, maximum


def compare(reference, candidate, frames):
    count, squared, maximum = 0, 0, 0
    difference = np.empty(BLOCK_ROWS * ROW_SAMPLES, dtype=np.int16)
    square = np.empty(difference.size, dtype=np.int32)
    with reference.open('rb') as original, candidate.open('rb') as decoded:
        for _ in range(frames):
            left = original.read(FRAME_BYTES)
            right = decoded.read(FRAME_BYTES)
            if len(left) != FRAME_BYTES or len(right) != len(left):
                raise ValueError('truncated RGB quality input')
            frame_squared, frame_maximum = frame_error(left, right, difference, square)
            squared += frame_squared
            maximum = max(maximum, frame_maximum)
            count += FRAME_BYTES
        if original.read(1) or decoded.read(1):
            raise ValueError('unexpected RGB frame count')
    mse = squared / count
    return dict(rgb_samples=count, rgb_mse=mse, rgb_psnr_db=10 * math.log10(255 * 255 / mse) if mse else None,
                maximum_channel_error=maximum)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('folder', type=Path)
    args = parser.parse_args()
    metadata = json.loads((args.folder / 'metadata.json').read_text())
    rows = []
    for scene in metadata['scenes']:
        stem = f'{scene["scene"]}-{scene["rate"]}'
        verify_file(args.folder / (stem + '.rgb'), scene['rgb_sha256'], scene['count'] * FRAME_BYTES)
        verify_file(args.folder / (stem + '.h264'), scene['h264_sha256'], scene['h264_bytes'])
        output = args.folder / (stem + '-decoded.rgb')
        command = ['ffmpeg', '-hide_banner', '-loglevel', 'error', '-i', str(args.folder / (stem + '.h264')),
                   '-vf', 'scale=in_color_matrix=bt709:in_range=limited:out_range=full,format=rgb24',
                   '-f', 'rawvideo', '-y', str(output)]
        subprocess.run(command, check=True, timeout=60)
        row = compare(args.folder / (stem + '.rgb'), output, scene['count'])
        row.update(scene=scene['scene'], command=command, h264_sha256=scene['h264_sha256'],
                   reference_sha256=scene['rgb_sha256'])
        rows.append(row)
        print(scene['scene'], row['rgb_psnr_db'], 'RGB PSNR dB (None means exact)', flush=True)
    result = dict(boundary='Original RGB versus decoded H.264 converted from limited BT.709 to full RGB; includes chroma subsampling',
                  ffmpeg=subprocess.check_output(['ffmpeg', '-version'], text=True),
                  source_sha256=hashlib.sha256(Path(__file__).read_bytes()).hexdigest(), scenes=rows)
    (args.folder / 'quality.json').write_text(json.dumps(result, indent=2) + '\n')


if __name__ == '__main__':
    main()
