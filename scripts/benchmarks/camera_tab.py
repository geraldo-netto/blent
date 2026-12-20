"""T2820. Consent and exclusive device requirements are the same as camera_live."""
from bisect import bisect_left
import os
import statistics
import subprocess as sp
import sys
import tempfile

from camera_live import Present, Trial, reserved, segment
from camera_lag import report


def presentation(reads, paints, timestamps):
    swaps = sorted(set(timestamps))
    ages = []
    used = set()
    for frame, paint in paints.items():
        index = bisect_left(swaps, paint)
        if index == len(swaps) or index in used:
            continue
        used.add(index)
        ages.append((swaps[index] - reads[frame-1]/1000)/1000)
    print('painted', len(paints), 'distinct subsequent completions', len(ages))
    print('reader to next post-paint swap ms p50/p95 first/last 30 medians',
          statistics.median(ages), statistics.quantiles(ages, n=20)[18],
          statistics.median(ages[:30]), statistics.median(ages[-30:]))


class Tab(Trial):
    def __init__(self, pair, gui, visible):
        super().__init__(pair, gui)
        self.paints = {}
        self.visible = visible
        self.present = Present()
        self.present.watch(b'"Blent camera trial"')

    def receive(self):
        line = self.gui.stdout.readline().split()
        if not line:
            raise ValueError('window closed')
        if line[0] == b'paint':
            self.paints[int(line[1])] = int(line[2])
        self.present.poll()
        return line[0].decode()

    def finish(self):
        report(self.reads)
        self.gui.stdin.close()
        try:
            self.gui.wait(timeout=4)
        except sp.TimeoutExpired:
            self.gui.terminate()
            raise
        while self.gui.stdout.peek(1):
            self.receive()
        if self.gui.wait(timeout=4) or self.visible != bool(self.paints):
            raise ValueError('unexpected tab state')
        print('published FPS', (len(self.published)-1)*1e9/(self.published[-1]-self.published[0]))
        swaps = self.present.finish()
        print("Present swaps", len(swaps))
        if self.visible:
            presentation(self.reads, self.paints, swaps)


def main(path, camera):
    with reserved(path) as pair, tempfile.TemporaryDirectory() as root:
        for mode in ['hidden', 'visible']:
            with sp.Popen(['target/release/camera-trial', mode], stdin=sp.PIPE, stdout=sp.PIPE,
                          env=dict(os.environ, TMPDIR=root, XDG_CONFIG_HOME=root)) as gui:
                if gui.stdout.readline() != b'ready\n':
                    raise ValueError('window unavailable')
                segment(Tab(pair, gui, mode == 'visible'), camera)


if __name__ == '__main__':
    main(*sys.argv[1:])
