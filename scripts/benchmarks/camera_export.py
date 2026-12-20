"""T2761. Linux x86-64, exclusively reserved idle Blent Front node, synthetic data only."""
import fcntl
import os
import resource
from pathlib import Path
import stat
import struct
import subprocess
import sys
import time

from camera_decode import replay, source

SIZE = 1280 * 720 * 3 // 2


def configure(output, fps):
    fcntl.flock(output, fcntl.LOCK_EX | fcntl.LOCK_NB)
    info = os.fstat(output.fileno())
    node = Path(f'/sys/dev/char/{os.major(info.st_rdev)}:{os.minor(info.st_rdev)}')
    if not stat.S_ISCHR(info.st_mode) or (node / 'name').read_text().strip() != 'Blent Front':
        raise ValueError('expected Blent Front')
    if (node / 'buffers').read_text().strip() != '0':
        raise ValueError('active buffers')
    fmt = struct.pack('=I4xII4s9I152x', 2, 1280, 720, b'YU12', 1, 1280, SIZE, 1, 0xfeedcafe, 0, 1, 2, 1)
    if fcntl.ioctl(output, 0xc0d05605, fmt)[:56] != fmt[:56]:
        raise ValueError('layout or color changed')
    rate = struct.pack('=I8xII184x', 2, 1, fps)
    if struct.unpack_from('=II', fcntl.ioctl(output, 0xc0cc5616, rate), 12) != (1, fps):
        raise ValueError('rate changed')


def export(output, reader, preview, frame):
    preview.stdin.write(frame)
    preview.stdin.flush()
    if len(preview.stdout.read(4)) != 4:
        raise ValueError('preview failed')
    if output.write(frame) != SIZE:
        raise ValueError('short write')
    if reader.read(SIZE) != frame:
        raise ValueError('readback differs')


def run(root, path, fps, mode, packets, serial):
    with open(path, 'r+b', buffering=0) as output:
        configure(output, fps)
        with open(path, 'rb', buffering=0) as reader, subprocess.Popen(
                ['target/release/examples/camera_preview_trial'],
                stdin=subprocess.PIPE, stdout=subprocess.PIPE) as preview:
            os.set_blocking(reader.fileno(), False)
            if os.fstat(reader.fileno()).st_rdev != os.fstat(output.fileno()).st_rdev:
                raise ValueError('reader changed')
            cpu = time.process_time()
            row = replay(root, packets, 1280, 720, mode, False, serial, fps,
                         lambda frame: export(output, reader, preview, frame))
            before = resource.getrusage(resource.RUSAGE_CHILDREN)
            preview.stdin.close()
            preview.wait(timeout=2)
            after = resource.getrusage(resource.RUSAGE_CHILDREN)
            extra = (after.ru_utime + after.ru_stime - before.ru_utime - before.ru_stime)
            print(fps, mode, row['returncode'], row['unique_frames'], row['unique_fps'],
                  row['age_p95_ms'], row['cpu_ms'], (time.process_time()-cpu+extra)*1000,
                  row['sha256'], flush=True)
            return row


def check_failure(row):
    if not row['returncode'] or row['frames']:
        raise ValueError('expected VA-API startup failure')


def main(root, path):
    root.mkdir(exist_ok=False)
    for fps in (60, 30):
        case = root / str(fps)
        case.mkdir()
        packets = source(case, 1280, 720, 120, fps)
        expected = None
        for i, mode in enumerate(['/dev/dri/missing', 'software', '/dev/dri/renderD128', '/dev/dri/renderD129']):
            row = run(case, path, fps, mode, packets, i)
            if i == 0:
                check_failure(row)
                continue
            expected = expected or row['sha256']
            if row['returncode'] or row['unique_frames'] != 120 or expected != row['sha256']:
                raise ValueError('decode mismatch')


if __name__ == '__main__':
    main(Path(sys.argv[1]), sys.argv[2])
