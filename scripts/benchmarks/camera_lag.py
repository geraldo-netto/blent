"""T2754 synthetic readback on an idle Linux Blent Front node under Xvfb."""
from contextlib import contextmanager
import os
from pathlib import Path
import statistics
import subprocess
import sys
import time

from camera_decode import replay, source
from camera_export import configure, SIZE


@contextmanager
def devices(path):
    with open(path, 'r+b', buffering=0) as writer:
        configure(writer, 30)
        with open(path, 'rb', buffering=0) as reader:
            if os.fstat(reader.fileno()).st_rdev != os.fstat(writer.fileno()).st_rdev:
                raise ValueError('reader changed')
            os.set_blocking(reader.fileno(), False)
            yield writer, reader


def deliver(writer, reader, frame):
    if writer.write(frame) != SIZE or reader.read(SIZE) != frame:
        raise ValueError('lost or changed frame')
    return time.monotonic_ns()


def report(times):
    gaps = [(b-a)/1e6 for a, b in zip(times, times[1:])]
    print(len(times), 'frames, reader ms p50/p95/max', statistics.median(gaps),
          statistics.quantiles(gaps, n=20)[18], max(gaps))


class Trial:
    def __init__(self, pair, gui):
        self.pair = pair
        self.gui = gui
        self.reads = []
        self.published = []
        self.ages = {}

    def send(self, frame):
        self.reads.append(deliver(*self.pair, frame))
        if self.gui:
            self.gui.stdin.write(frame)
            self.gui.stdin.flush()
            while self.receive() != 'published':
                pass
            self.published.append(time.monotonic_ns())

    def receive(self):
        line = self.gui.stdout.readline().split()
        if not line:
            raise ValueError('GUI closed')
        if line[0] == b'rendered':
            self.ages[int(line[1])] = int(line[2])/1000
        return line[0].decode()

    def finish(self):
        report(self.reads)
        if not self.gui:
            return
        self.gui.stdin.close()
        while self.gui.stdout.peek(1):
            self.receive()
        if self.gui.wait(timeout=3):
            raise ValueError('GUI failed')
        ages = list(self.ages.values())
        print('published FPS', (len(self.published)-1)*1e9/(self.published[-1]-self.published[0]),
              'rendered', len(ages), 'ms p50/p95 first/last 30 medians',
              statistics.median(ages), statistics.quantiles(ages, n=20)[18],
              statistics.median(ages[:30]), statistics.median(ages[-30:]))


def run(root, packets, pair, gui):
    trial = Trial(pair, gui)
    row = replay(root, packets, 1280, 720, 'software', False, int(bool(gui)), 30, trial.send)
    if row['returncode'] or row['unique_frames'] != len(packets):
        raise ValueError('incomplete replay')
    trial.finish()
    print('sink p50/p95', row['age_p50_ms'], row['age_p95_ms'])


def main(root, path):
    root.mkdir(exist_ok=False)
    packets = source(root, 1280, 720, 180)
    with devices(path) as pair:
        run(root, packets, pair, None)
        with subprocess.Popen(['target/release/examples/preview_latency'],
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE) as gui:
            if gui.stdout.readline() != b'ready\n':
                raise ValueError('GUI unavailable')
            run(root, packets, pair, gui)


if __name__ == '__main__':
    main(Path(sys.argv[1]), sys.argv[2])
