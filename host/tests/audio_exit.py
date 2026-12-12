"""T1940: PipeWire failure exits and diagnostics across the READY boundary."""
import os
from pathlib import Path
import select
import socket
import subprocess
import sys
import tempfile
import time

from audio_speakers import retire


def audio(helper, env, name):
    return subprocess.Popen([helper, '40', name, 'speakers'], env=env,
                            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE)


def failure(helper, ready):
    status = helper.wait(timeout=5)
    output, log = helper.stdout.read(), helper.stderr.read()
    assert bool(output.startswith(b'READY\n')) == ready, (output, log)
    assert status != 0 and b'PipeWire' in log, (status, log)


def before_ready(helper, directory, env):
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as server:
        server.bind(str(directory / 'pipewire-0'))
        server.listen()
        server.settimeout(5)
        client = audio(helper, env, 'blent_pre_ready_failure')
        try:
            native, _ = server.accept()
            native.close()
            failure(client, False)
        finally:
            retire(client)


def failed_publication(helper, env):
    # T2487: keep stdin open. The failed announcement must stop the helper.
    command = [helper, '40', 'blent_ready_failure', 'speakers']
    with open('/dev/full', 'wb') as sink, subprocess.Popen(
            command, env=env, stdin=subprocess.PIPE, stdout=sink, stderr=subprocess.PIPE) as child:
        try:
            status = child.wait(timeout=5)
            log = child.stderr.read()
            assert status != 0 and b'READY' in log, (status, log)
        finally:
            retire(child)


def after_ready(helper, directory, env):
    server = subprocess.Popen(['pipewire'], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        deadline = time.monotonic() + 5
        while not (directory / 'pipewire-0').exists():
            assert server.poll() is None and time.monotonic() < deadline, 'private PipeWire unavailable'
            time.sleep(.02)
        failed_publication(helper, env)
        client = audio(helper, env, 'blent_post_ready_failure')
        try:
            assert select.select([client.stdout], [], [], 5)[0], 'server-loss readiness timeout'
            assert client.stdout.peek(6).startswith(b'READY\n')
            retire(server)
            failure(client, True)
        finally:
            retire(client)
    finally:
        retire(server)


def main(helper):
    for scenario in (before_ready, after_ready):
        with tempfile.TemporaryDirectory(prefix='blent-pipewire-failure-') as location:
            env = dict(os.environ, XDG_RUNTIME_DIR=location, PIPEWIRE_RUNTIME_DIR=location,
                       PIPEWIRE_REMOTE='pipewire-0')
            scenario(helper, Path(location), env)


if __name__ == '__main__':
    main(sys.argv[1])
