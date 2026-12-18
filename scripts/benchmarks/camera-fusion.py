#!/usr/bin/env python3
"""T817: compare preview progress with a deliberately unread output pipe.
A fused FFmpeg split shares synchronous output backpressure. The existing decoded
latest-value fanout can retain one bounded sink frame while preview keeps moving.
No real V4L2 node is opened. This is a pipe-stall replay, not V4L2 acceptance.
"""
import camera_decode
import profile_process as owned
import json
import os
from pathlib import Path
import select
import subprocess
import tempfile
import time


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
    try:
        command = trial_command(path, fused, write_fd)
        started = time.monotonic()
        child = owned.start(command, stdout=subprocess.PIPE, stderr=subprocess.PIPE, pass_fds=(write_fd,))
        return child, command, started
    finally:
        os.close(write_fd)


def observe_preview(child, started, fused):
    received = 0
    first = None
    # Model one bounded retained sink value; independent fanout does not wait.
    latest = None
    os.set_blocking(child.stdout.fileno(), False)
    deadline = started + 2.0
    while time.monotonic() < deadline:
        ready, _, _ = select.select([child.stdout], [], [], min(.05, max(0, deadline - time.monotonic())))
        if not ready:
            continue
        data = os.read(child.stdout.fileno(), 65536)
        if not data:
            break
        received += len(data)
        if first is None:
            first = (time.monotonic() - started) * 1000
        if not fused:
            latest = data
    return dict(fused=fused, complete_preview_frames=received // (160 * 120 * 3 // 2),
                first_byte_ms=first, observation_ms=(time.monotonic() - started) * 1000)


def trial(path, fused):
    read_fd, write_fd = os.pipe()
    try:
        child, command, started = start_trial(path, fused, write_fd)
        with child.stdout, child.stderr:
            try:
                outcome = observe_preview(child, started, fused)
            finally:
                owned.stop(child)
            outcome['stderr'] = child.stderr.read().decode(errors='replace')
        outcome['command'] = command
        return outcome
    finally:
        os.close(read_fd)


def main():
    with tempfile.TemporaryDirectory(prefix='blent-camera-fusion-') as temporary:
        root=Path(temporary)
        camera_decode.source(root,160,120,300)
        rows=[trial(root/'160x120.h264',mode) for mode in [False,True]]
        assert rows[0]['complete_preview_frames']==300, rows
        assert rows[1]['complete_preview_frames']<300, rows
        print(json.dumps(rows,indent=2))


if __name__ == '__main__':
    main()
