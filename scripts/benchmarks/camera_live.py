"""Consented USB-only T2754 trial. Reserve an idle Blent Front node first."""
import json
import subprocess as sp
import sys
import time
import uuid
from contextlib import contextmanager
from concurrent.futures import ThreadPoolExecutor
from bisect import bisect_left

from camera_decode import command
from camera_present import Present
from camera_lag import SIZE, Trial, deliver, devices

APP = 'com.blent.scaletrial'


def shell(*args):
    return sp.check_output(['adb', '-d', 'shell', *args], timeout=10)


def private(*args):
    return shell('run-as', APP, *args)


def start(case, camera, size, seconds, rate):
    shell('am', 'start-foreground-service', '-n', APP+'/.ScaleTrial',
          '--es', 'case', case, '--es', 'camera', camera, '--es', 'input', size,
          '--es', 'output', size, '--ei', 'seconds', str(seconds), '--ez', 'live', 'true', '--ei', 'rate', str(rate))


def result(case):
    for _ in range(50):
        if private('ls', 'files').find(b'result.json') >= 0:
            row = json.loads(private('cat', 'files/result.json'))
            if row['case'] == case:
                return row
        time.sleep(.1)
    raise TimeoutError('no matching service result')


@contextmanager
def pipe(case):
    private('mkdir', '-p', 'files')
    path = 'files/'+case
    private('mkfifo', path)
    try:
        with sp.Popen(['adb', '-d', 'exec-out', 'run-as', APP, 'timeout', '20',
                       'cat', path], stdout=sp.PIPE) as usb:
            try:
                time.sleep(.25)
                yield usb.stdout
            finally:
                if usb.poll() is None:
                    usb.terminate()
    finally:
        private('rm', path)


def relay(data, sink):
    offsets, times = [0], [0]
    with sink:
        while chunk := data.read1(65536):
            times.append(time.monotonic_ns())
            offsets.append(offsets[-1]+len(chunk))
            sink.write(chunk)
            sink.flush()
    return offsets, times


def gaps(row, trace, reads):
    offsets, times = trace
    arrivals = [times[bisect_left(offsets, end)] for end in row['ends']]
    for name, stamps in [('PTS', [t*1000 for t in row['pts_us']]),
                         ('codec', row['received_ns']), ('USB', arrivals), ('reader', reads)]:
        intervals = [(b-a)/1e6 for a, b in zip(stamps, stamps[1:])]
        print(name, 'largest gap ms / index / max before final',
              round(max(intervals), 2), intervals.index(max(intervals))+1,
              round(max(intervals[:-1], default=0), 2))


def segment(trial, camera, size='1280x720', seconds=8, rate=30):
    case = str(uuid.uuid4())
    cmd = command(1280, 720, 'software', False)
    cmd[-5:-5] = ['-fps_mode', 'passthrough']
    with pipe(case) as data:
        start(case, camera, size, seconds, rate)
        with ThreadPoolExecutor(1) as pool, sp.Popen(cmd, stdin=sp.PIPE, stdout=sp.PIPE) as decoder:
            trace = pool.submit(relay, data, decoder.stdin)
            while frame := decoder.stdout.read(SIZE):
                trial.send(frame)
    row = result(case)
    if row.get('error'):
        raise ValueError(row['error'])
    print(size, 'distinct PTS', row['distinct_pts'], 'decoded', len(trial.reads))
    if decoder.returncode or not row['retired'] or row['distinct_pts'] != len(trial.reads):
        raise ValueError('incomplete live stream')
    gaps(row, trace.result(), trial.reads)
    trial.finish()
    return row


@contextmanager
def reserved(path):
    if sp.run(['fuser', path]).returncode != 1:
        raise ValueError('webcam busy or unavailable')
    with devices(path) as pair:
        try:
            yield pair
        finally:
            deliver(*pair, bytes([16])*(1280*720) + bytes([128])*(1280*360))


class Visible(Trial):
    def __init__(self, pair, gui):
        super().__init__(pair, gui)
        self.present = Present()
        self.present.watch()

    def send(self, frame):
        super().send(frame)
        self.present.poll()

    def finish(self):
        super().finish()
        self.present.report([t//1000 for t in self.reads])


def main(path, camera):
    with reserved(path) as pair:
        segment(Trial(pair, None), camera)
        with sp.Popen(['target/release/examples/preview_latency'],
                      stdin=sp.PIPE, stdout=sp.PIPE) as gui:
            if gui.stdout.readline() != b'ready\n':
                raise ValueError('GUI unavailable')
            segment(Visible(pair, gui), camera)


if __name__ == '__main__':
    main(*sys.argv[1:])
