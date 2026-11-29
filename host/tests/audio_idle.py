"""T1941: an idle native audio loop does not poll for worker exit."""
import os
from pathlib import Path
import select
import subprocess
import sys
import tempfile
import time

from audio_speakers import retire


def idle_switches(helper):
    stat = Path(f'/proc/{helper.pid}/task/{helper.pid}/status').read_text().splitlines()
    return int(next(line.partition(':')[2] for line in stat if line.startswith('voluntary_ctxt_switches:')))


def observe(helper):
    assert select.select([helper.stdout], [], [], 5)[0], 'native audio readiness timeout'
    assert helper.stdout.readline() == b'READY\n'
    begin = idle_switches(helper)
    deadline = time.monotonic() + 0.6
    while (remaining := deadline - time.monotonic()) > 0:
        if select.select([helper.stdout], [], [], remaining)[0]:
            assert os.read(helper.stdout.fileno(), 8192), 'helper exited during idle observation'
    return idle_switches(helper) - begin


def check(executable, env, direction):
    helper = subprocess.Popen([executable, '40', 'blent_idle_' + direction, direction], env=env,
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    try:
        switches = observe(helper)
        assert switches < 30, f'{direction} idle main loop scheduled {switches} voluntary switches'
        helper.stdin.close()
        assert helper.wait(timeout=2) == 0, helper.stderr.read()
    finally:
        retire(helper)


def main(executable):
    with tempfile.TemporaryDirectory(prefix='blent-native-audio-idle-') as location:
        env = dict(os.environ, XDG_RUNTIME_DIR=location, PIPEWIRE_RUNTIME_DIR=location,
                   PIPEWIRE_REMOTE='pipewire-0')
        server = subprocess.Popen(['pipewire'], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        try:
            socket = Path(location) / 'pipewire-0'
            deadline = time.monotonic() + 5
            while not socket.exists():
                assert server.poll() is None and time.monotonic() < deadline, 'private PipeWire unavailable'
                time.sleep(.02)
            for direction in ('microphone', 'speakers'):
                check(executable, env, direction)
        finally:
            retire(server)


if __name__ == '__main__':
    main(sys.argv[1])
