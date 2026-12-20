"""T2763. Synthetic AVC ladder, one uninterrupted 720p30 reader."""
from pathlib import Path
import re
import subprocess
import sys
import time

from camera_lag import deliver, devices, report, SIZE

SOURCE = ['-f', 'lavfi', '-i', 'testsrc2=size=1280x720:rate=30:duration=2']


def ffmpeg(args):
    return subprocess.run(['ffmpeg', '-nostdin', '-hide_banner', '-nostats', '-filter_threads', '1',
                           *args], check=True, capture_output=True, timeout=20)


def segment(root, size, fps, kbps):
    path = root / f'{size}-{fps}-{kbps}.mkv'
    ffmpeg([*SOURCE, '-vf', f'fps={fps},scale={size}', '-c:v', 'libx264', '-threads', '1',
            '-preset', 'veryfast', '-tune', 'zerolatency', '-b:v', f'{kbps}k',
            '-maxrate', f'{kbps}k', '-bufsize', f'{kbps}k', str(path)])
    raw = root / (path.stem + '.yuv')
    ffmpeg(['-i', str(path), '-vf', 'fps=30,scale=1280:720', '-pix_fmt', 'yuv420p',
            '-f', 'rawvideo', str(raw)])
    if raw.stat().st_size != SIZE * 60:
        raise ValueError('incomplete segment')
    result = ffmpeg([*SOURCE, '-f', 'rawvideo', '-pix_fmt', 'yuv420p', '-s', '1280x720',
                     '-r', '30', '-i', str(raw), '-lavfi', 'ssim', '-f', 'null', '-'])
    print(path.stem, 'container kbps', path.stat().st_size/250, 'SSIM',
          re.search(r'All:([0-9.]+)', result.stderr.decode())[1], flush=True)
    return raw


def main(root, path):
    root.mkdir(exist_ok=False)
    high = segment(root, '1280:720', 30, 6000)
    middle = segment(root, '1280:720', 15, 3000)
    low = segment(root, '640:360', 15, 1500)
    fixed = segment(root, '1280:720', 30, 1500)
    with devices(path) as pair:
        times = []
        start = time.monotonic()
        for file in [high, middle, low, middle, high, fixed, high]:
            with file.open('rb') as stream:
                for _ in range(60):
                    frame = stream.read(SIZE)
                    time.sleep(max(0, start+len(times)/30-time.monotonic()))
                    times.append(deliver(*pair, frame))
        report(times)


if __name__ == '__main__':
    main(Path(sys.argv[1]), sys.argv[2])
