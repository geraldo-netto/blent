"""Observe FFmpeg frame advancement through completion or caller cancellation."""
import os
import selectors
import subprocess
import sys
import time

import profile_process as owned


class FrameProgress:
    def __init__(self, now):
        self.frame = 0
        self.last = now

    def observe(self, line, now):
        if line.startswith(b'frame='):
            number = int(line.partition(b'=')[2])
            if number > self.frame:
                self.frame, self.last = number, now
                return number
        return None

    def stalled(self, now):
        return now - self.last >= 180


def progress_command(command):
    return [command[0], '-nostats', '-progress', 'pipe:1', *command[1:]]


def observe_process(stream, evidence):
    progress = FrameProgress(time.monotonic())
    remainder = b''
    reported = False
    with selectors.DefaultSelector() as selector:
        selector.register(stream, selectors.EVENT_READ)
        while True:
            if selector.select(10):
                data = os.read(stream.fileno(), 8192)
                if not data:
                    return
                lines = (remainder + data).split(b'\n')
                remainder = lines.pop()
                for line in lines:
                    count = progress.observe(line, time.monotonic())
                    if count is not None:
                        print(count, file=evidence, flush=True)
                        reported = False
            if progress.stalled(time.monotonic()) and not reported:
                print(f'FFmpeg has reported no frame advance for 180s at frame {progress.frame}', file=sys.stderr, flush=True)
                reported = True


def run(command, log):
    with log.open('wb') as errors, log.with_suffix('.frames').open('w') as evidence:
        process = owned.start(command, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=errors)
        try:
            observe_process(process.stdout, evidence)
            return subprocess.CompletedProcess(command, owned.wait(process))
        finally:
            owned.close(process)
