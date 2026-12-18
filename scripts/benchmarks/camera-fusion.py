#!/usr/bin/env python3
"""T817: compare preview progress with a deliberately unread output pipe.
A fused FFmpeg split shares synchronous output backpressure. The existing decoded
latest-value fanout can retain one bounded sink frame while preview keeps moving.
Stall evidence needs preview progress, a nonwritable sink, and a live process that
the observer stops after the observation window.
No real V4L2 node is opened. This is a pipe-stall replay, not V4L2 acceptance.
"""
from array import array
import camera_decode
import fcntl
import profile_process as owned
import json
import os
from pathlib import Path
import select
import signal
import subprocess
import tempfile
import termios
import time


OBSERVATION_SECONDS = 2.0
PREVIEW_FRAMES = 300


def trial_command(path, fused, sink):
    command = camera_decode.command(160, 120, 'software', False)
    command[command.index('pipe:0')] = str(path)
    if not fused:
        return command
    at = command.index('-vf')
    filters = command[at + 1]
    return command[:at] + [
        '-filter_complex_threads', '1', '-filter_complex', '[0:v]' + filters + ',split=2[p][s]',
        '-map', '[p]', '-threads', '1', '-c:v', 'rawvideo', '-f', 'rawvideo', 'pipe:1',
        '-map', '[s]', '-threads', '1', '-c:v', 'rawvideo', '-f', 'rawvideo', f'pipe:{sink}',
    ]


def start_trial(path, fused, write_fd):
    command = trial_command(path, fused, write_fd)
    started = time.monotonic()
    child = owned.start(command, stdout=subprocess.PIPE, stderr=subprocess.PIPE, pass_fds=(write_fd,))
    return child, command, started


def observe_preview(child, started, fused):
    received = 0
    first = None
    preview_closed = False
    # Model one bounded retained sink value; independent fanout does not wait.
    latest = None
    os.set_blocking(child.stdout.fileno(), False)
    deadline = started + OBSERVATION_SECONDS
    while time.monotonic() < deadline:
        ready, _, _ = select.select([child.stdout], [], [], min(.05, max(0, deadline - time.monotonic())))
        if not ready:
            continue
        data = os.read(child.stdout.fileno(), 65536)
        if not data:
            preview_closed = True
            break
        received += len(data)
        if first is None:
            first = (time.monotonic() - started) * 1000
        if not fused:
            latest = data
    return dict(fused=fused, complete_preview_frames=received // (160 * 120 * 3 // 2),
                first_byte_ms=first, observation_ms=(time.monotonic() - started) * 1000,
                preview_closed=preview_closed)


def observe_exit(child, started):
    deadline = started + OBSERVATION_SECONDS
    while True:
        # Preserve the original process group identity until owned.stop reaps it.
        status = os.waitid(os.P_PID, child.pid, os.WEXITED | os.WNOHANG | os.WNOWAIT)
        remaining = deadline - time.monotonic()
        if status is not None or remaining <= 0:
            return status
        time.sleep(min(.01, remaining))


def sink_occupancy(read_fd, write_fd):
    capacity = fcntl.fcntl(read_fd, fcntl.F_GETPIPE_SZ)
    pending = array('i', [0])
    fcntl.ioctl(read_fd, termios.FIONREAD, pending, True)
    # Pipe buffers can exhaust their slots while leaving unused bytes.
    probe = select.poll()
    probe.register(write_fd, select.POLLOUT)
    return dict(capacity_bytes=capacity, pending_bytes=pending[0], write_poll_ready=bool(probe.poll(0)))


def trial(path, fused):
    read_fd, write_fd = os.pipe()
    try:
        child, command, started = start_trial(path, fused, write_fd)
        with child.stdout, child.stderr:
            try:
                outcome = observe_preview(child, started, fused)
                if fused:
                    outcome['sink'] = sink_occupancy(read_fd, write_fd)
                observed_exit = observe_exit(child, started)
            finally:
                exit_code = owned.stop(child)
            outcome['exit_code'] = exit_code
            outcome['intentionally_stopped'] = observed_exit is None and exit_code == -signal.SIGKILL
            outcome['stderr'] = child.stderr.read().decode(errors='replace')
        outcome['command'] = command
        return outcome
    finally:
        try:
            os.close(write_fd)
        finally:
            os.close(read_fd)


def observed_stall(fused):
    sink = fused['sink']
    return (fused['first_byte_ms'] is not None and fused['complete_preview_frames'] < PREVIEW_FRAMES
            and not fused['preview_closed'] and fused['intentionally_stopped'] and not fused['stderr']
            and sink['pending_bytes'] > 0 and not sink['write_poll_ready'])


def verify_trials(independent, fused):
    if independent['complete_preview_frames'] != PREVIEW_FRAMES or independent['exit_code'] != 0:
        raise RuntimeError(f'Independent FFmpeg did not complete the preview replay: {independent}')
    if not observed_stall(fused):
        raise RuntimeError(f'Fused FFmpeg did not demonstrate output backpressure: {fused}')


def main():
    with tempfile.TemporaryDirectory(prefix='blent-camera-fusion-') as temporary:
        root = Path(temporary)
        camera_decode.source(root, 160, 120, PREVIEW_FRAMES)
        rows = [trial(root / '160x120.h264', mode) for mode in [False, True]]
        verify_trials(*rows)
        print(json.dumps(rows, indent=2))


if __name__ == '__main__':
    main()
