"""Observe finite native workflows at checkpoints. Silence alone cannot prove a stall."""
from contextlib import contextmanager
import os
import re
import signal
import subprocess
import sys
import threading
import time

from native_process_tree import terminate


class Progress:
    """Only complete, bounded records count. Keep the latest ordinal and stage."""
    def __init__(self):
        self.completed = 0
        self.stage = ''
        self.case_records = 0
        self.mutant_records = 0
        self.stall = ''
        self.fragment = b''
        self.discard = False

    def record(self, line):
        ordinal = re.fullmatch(r'BLENT_PROGRESS ([0-9]{1,12})', line)
        if ordinal:
            self.completed = max(self.completed, int(ordinal[1]))
        elif line.startswith('BLENT_STALLED ') and line[14:].strip():
            self.stall = line[14:][:256]
        elif re.match(r'^test(?: |_)\S.* \.\.\. (?:ok|FAILED|FAIL|ERROR)$', line):
            self.case_records += 1
            self.stage = line[:256]
        elif re.match(r'^(?:caught|MISSED|unviable|TIMEOUT)\s+.+\.rs:\d+:\d+: ', line, re.IGNORECASE):
            self.mutant_records += 1
            self.stage = line[:256]
        elif re.match(r'^(?:> Task |Finished |Compiling |CC\s)', line):
            self.stage = line[:256]

    def feed(self, chunk):
        parts = (self.fragment + chunk).split(b'\n')
        for line in parts[:-1]:
            if not self.discard and len(line) <= 4096:
                self.record(line.decode(errors='replace').strip())
            self.discard = False
        self.fragment = parts[-1]
        if self.discard or len(self.fragment) > 4096:
            self.discard = True
            self.fragment = b''

    def read(self, stream):
        # Snapshot the written extent; continuously arriving output cannot hold
        # the owner inside a checkpoint or allocate an arbitrarily long line.
        end = os.fstat(stream.fileno()).st_size
        while stream.tell() < end:
            self.feed(stream.read(min(65536, end - stream.tell())))

    def snapshot(self):
        return dict(completed=self.completed, test_records=self.case_records, mutant_records=self.mutant_records, stage=self.stage)


@contextmanager
def cancellation():
    if threading.current_thread() is not threading.main_thread():
        yield
        return
    def cancelled(_signum, _frame):
        raise KeyboardInterrupt('native workflow cancelled')
    old = signal.signal(signal.SIGTERM, cancelled)
    try:
        yield
    finally:
        signal.signal(signal.SIGTERM, old)


def wait_for_checkpoint(child, delay, cancel):
    try:
        return child.wait(timeout=delay if cancel is None else min(0.2, delay))
    except subprocess.TimeoutExpired:
        return None


def stop_running(child):
    if child.poll() is None:
        terminate(child)


def observe(child, reader, interval, cancel=None):
    progress = Progress()
    checkpoints = 0
    next_check = time.monotonic() + interval
    while True:
        if cancel is not None and cancel.is_set():
            stop_running(child)
            return dict(status='cancelled', progress=progress.snapshot(), checkpoints=checkpoints)
        delay = max(0, next_check - time.monotonic())
        code = wait_for_checkpoint(child, delay, cancel)
        if code is None and time.monotonic() < next_check:
            continue
        next_check = time.monotonic() + interval
        progress.read(reader)
        if progress.stall:
            if code is None:
                terminate(child)
            return dict(status='stalled', reason=progress.stall, progress=progress.snapshot(), checkpoints=checkpoints)
        if code is not None:
            return dict(status='completed', code=code, progress=progress.snapshot(), checkpoints=checkpoints)
        checkpoints += 1
        print(f'Checkpoint {checkpoints}, {reader.name}: {progress.snapshot()}', file=sys.stderr, flush=True)


def supervise(command, directory, environment, log, interval, stdout=None, cancel=None):
    """Retain original process/tree ownership through cancellation and settlement.

    Separate stdout may carry bounded machine data. The caller owns that stream.
    stderr stays in the checkpoint log, including on launch failure or stall.
    """
    if not 0 < interval < float('inf'):
        raise ValueError('monitor interval must be positive and finite')
    started = time.monotonic()
    with log.open('wb') as output, log.open('rb') as reader:
        try:
            child = subprocess.Popen(command, cwd=directory, env=environment, stdin=subprocess.DEVNULL,
                                     stdout=output if stdout is None else stdout, stderr=output,
                                     start_new_session=os.name != 'nt')
        except OSError as error:
            output.write(str(error).encode())
            return dict(status='tool_error', error=str(error), command=command)
        try:
            with cancellation():
                outcome = observe(child, reader, interval, cancel)
        except BaseException:
            # A completed wait has released the PID even if the final log read fails.
            if child.returncode is None:
                terminate(child)
            raise
    return dict(outcome, command=command, seconds=time.monotonic()-started)
