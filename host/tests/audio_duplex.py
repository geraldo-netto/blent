"""T2751. Two CLI owners, a simulated tablet and an isolated PipeWire graph."""
import os
from pathlib import Path
import signal
import socket
import subprocess
import sys
import threading
import struct
import tempfile
import time
from contextlib import ExitStack

from audio_speakers import retire
from audio_transport import ADB, forwarded_port, nodes


def until(read):
    deadline = time.monotonic() + 6
    while time.monotonic() < deadline:
        if result := read():
            return result
        time.sleep(.025)
    raise AssertionError('T2751 timed out waiting for resource transition')


def graph(env):
    objects = nodes(env)
    names = {item.get('info', {}).get('props', {}).get('node.name', '') for item in objects}
    defaults = [entry for item in objects for entry in item.get('metadata', [])
                if entry.get('key', '').startswith('default.audio.')]
    return {name for name in names if name.startswith('blent_')}, defaults


def request(stack, env, host, direction):
    root = Path(stack.enter_context(tempfile.TemporaryDirectory(dir=env['XDG_RUNTIME_DIR'])))
    adb = root / 'adb'
    adb.write_text(ADB)
    adb.chmod(0o700)
    fixture = dict(env, PATH=str(root) + os.pathsep + env['PATH'], BLENT_AUDIO_FIXTURE=str(root))
    process = subprocess.Popen([host, 'audio', '--serial', 'fixture', '--direction', direction],
                               env=fixture, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
    stack.callback(retire, process)
    invite = root / 'invitation'
    until(lambda: invite.exists() and invite.stat().st_size)
    words = invite.read_text().split()
    port = forwarded_port(root, words[words.index('port') + 1])
    token = words[words.index('token') + 1]
    return process, root, port, token


def consent(stack, session, direction):
    _, _, port, token = session
    peer = stack.enter_context(socket.create_connection(('127.0.0.1', port), timeout=3))
    channel = 1 if direction == 'microphone' else 2
    peer.sendall(b'BLAUREQ2' + token.encode() + bytes([7, 0, channel, 1]))
    with peer.makefile('rb') as stream:
        grant = stream.read(156)
    assert grant[:64] == token.encode() and grant[144] == channel
    worker = threading.Thread(target=traffic, args=(peer, channel, grant[136:144]))
    worker.start()
    stack.callback(worker.join, 4)
    stack.callback(peer.close)
    return peer


def traffic(peer, channel, generation):
    try:
        if channel == 2:
            while peer.recv(8192):
                pass
            return
        sequence = 0
        while True:
            header = generation + struct.pack('>QQHBB', sequence, sequence * 10000, 984, 1, 0)
            peer.sendall(header + bytes(984))
            sequence += 1
            time.sleep(.01)
    except OSError:
        return


def stopped(session):
    process, root, _, _ = session
    process.wait(timeout=5)
    assert not (root / 'mapping').exists(), 'reverse mapping retained after exit'


def pair(host, env, order):
    expected = set()
    before = graph(env)
    assert not before[0]
    with ExitStack() as stack:
        sessions = {}
        for direction in order:
            sessions[direction] = activate(stack, env, host, direction, expected, before[1])
        first, second = order
        session, _, name = sessions[first]
        session[0].send_signal(signal.SIGINT)
        stopped(session)
        assert session[0].returncode == 0
        expected.remove(name)
        until(lambda: graph(env) == (expected, before[1]))
        other, peer, _ = sessions[second]
        assert other[0].poll() is None
        peer.shutdown(socket.SHUT_RDWR)
        peer.close()
        stopped(other)
        until(lambda: graph(env) == before)
        new = request(stack, env, host, second)
        assert other[3] != new[3] and graph(env) == before
        with socket.create_connection(('127.0.0.1', new[2]), timeout=3) as stale:
            channel = 1 if second == 'microphone' else 2
            stale.sendall(b'BLAUREQ2' + other[3].encode() + bytes([7, 0, channel, 1]))
            assert stale.recv(1) == b'', 'previous invitation admitted on reconnect'
        assert graph(env) == before and new[0].poll() is None
        new[0].send_signal(signal.SIGINT)
        stopped(new)
        assert graph(env) == before


def activate(stack, env, host, direction, expected, defaults):
    session = request(stack, env, host, direction)
    assert graph(env) == (expected, defaults), 'replacement published before consent'
    peer = consent(stack, session, direction)
    name = 'blent_' + direction + '_' + session[3][:12]
    expected.add(name)
    until(lambda: graph(env) == (expected, defaults))
    return session, peer, name


def survivor(env, owner):
    session, peer, name = owner
    assert session[0].poll() is None and peer.fileno() >= 0
    route = (session[1] / 'mapping').read_text()
    node = next(item for item in nodes(env)
                if item.get('info', {}).get('props', {}).get('node.name') == name)
    return node['info']['props']['object.serial'], route


def recover_duplex(host, env):
    """T2826: lose each live peer and re-consent while its sibling stays bound."""
    expected, defaults = graph(env)
    assert not expected
    with ExitStack() as stack:
        owners = {key: activate(stack, env, host, key, expected, defaults)
                  for key in ('microphone', 'speakers')}
        for key, sibling in [('microphone', 'speakers'), ('speakers', 'microphone')]:
            before = survivor(env, owners[sibling])
            original, peer, name = owners[key]
            peer.shutdown(socket.SHUT_RDWR)
            peer.close()
            stopped(original)
            expected.remove(name)
            until(lambda: graph(env) == (expected, defaults))
            assert survivor(env, owners[sibling]) == before
            owners[key] = activate(stack, env, host, key, expected, defaults)
            assert owners[key][0][3] != original[3]
            assert survivor(env, owners[sibling]) == before
        for session, _, name in owners.values():
            session[0].send_signal(signal.SIGINT)
            stopped(session)
            assert session[0].returncode == 0
            expected.remove(name)
            until(lambda: graph(env) == (expected, defaults))


def main(host):
    with tempfile.TemporaryDirectory(prefix='blent-t2751-') as tmp:
        env = dict(os.environ, XDG_RUNTIME_DIR=tmp, PIPEWIRE_RUNTIME_DIR=tmp,
                   PIPEWIRE_REMOTE='pipewire-0', XDG_CONFIG_HOME=tmp, HOME=tmp)
        server = subprocess.Popen(['pipewire'], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        try:
            until(lambda: (Path(tmp) / 'pipewire-0').exists())
            pair(host, env, ('microphone', 'speakers'))
            pair(host, env, ('speakers', 'microphone'))
            recover_duplex(host, env)
        finally:
            retire(server)


if __name__ == '__main__':
    main(sys.argv[1])
