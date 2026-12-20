"""T2759. Check the first two seconds of AvcTrial against the moving pattern."""
import argparse
import hashlib
import math
import subprocess


def score(path, fps):
    raw = subprocess.check_output([
        'ffmpeg', '-v', 'error', '-xerror', '-i', path, '-vf', 'crop=1280:2:0:360',
        '-frames:v', str(2 * fps + 1), '-pix_fmt', 'yuv420p', '-f', 'rawvideo', '-'])
    if len(raw) != 3840 * 2 * fps:
        raise ValueError('Expected exactly two seconds of 720p test frames')
    error = 0
    previous = None
    for n in range(2 * fps):
        row = raw[n * 3840:n * 3840 + 1280]
        digest = hashlib.sha256(row).digest()
        if previous == digest:
            raise ValueError(f'Adjacent duplicate at frame {n}')
        previous = digest
        left = n * 16 % 1248
        for x, y in enumerate(row):
            gray = 255 if left <= x < left + 32 else 20 + 30 * (x // 160)
            error += (y - (16 + 219 * gray / 255)) ** 2
    print(f'{2 * fps} frames, centre row Y PSNR '
          f'{10 * math.log10(255 ** 2 * 1280 * 2 * fps / error):.2f} dB')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('path')
    parser.add_argument('fps', type=int, choices=[30, 60])
    args = parser.parse_args()
    score(args.path, args.fps)
