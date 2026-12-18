"""T2437/T2438 exercise whole cases through a private fake ADB transport."""
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import subprocess
import tempfile
from threading import Barrier
from types import SimpleNamespace
import unittest
from unittest.mock import patch

from test_benchmark_rect_power import RUN
from android_device import Device


ADB_FIXTURE = r'''
import os
import pathlib
import re
import sys
import time

root = pathlib.Path(__file__).parent
command = sys.argv[3:]
mode = (root / 'mode').read_text()
if command == ['features']:
    print('shell_v2')
elif command[-1] == '--query-raw':
    names = sorted((root / 'sessions').glob('*'))
    support = b'\x38\x01'
    sys.stdout.buffer.write(support)
    for path in names:
        name = path.name.encode()
        started = b'' if mode == 'unstarted' else b'\x58\x01'
        session = b'\x22' + bytes([len(name)]) + name + started
        sys.stdout.buffer.write(b'\x32' + bytes([len(session)]) + session)
    if (root / 'release').exists():
        (root / ('receipt-' + str(os.getpid()))).touch()
        expected = int((root / 'expected-receipts').read_text())
        if len(list(root.glob('receipt-*'))) >= expected:
            (root / 'finish').touch()
elif command[:5] == ['shell', '-T', 'perfetto', '--txt', '-c']:
    if mode == 'early':
        sys.exit(0)
    name = re.search(r'unique_session_name: "([^"]+)"', sys.stdin.read())[1]
    session = root / 'sessions' / name
    session.touch()
    while not (root / 'finish').exists():
        time.sleep(.005)
    sys.stdout.buffer.write(name.encode())
    session.unlink()
    sys.exit(1 if mode == 'lost' else 0)
elif '--background-wait' in command:
    sys.stdin.read()
    with (root / 'remote-paths').open('a') as paths:
        paths.write(command[-1] + '\n')
    print(765)
elif command[:3] == ['shell', 'kill', '-0']:
    sys.exit(1)
elif command[0] == 'pull':
    pathlib.Path(command[-1]).write_bytes(b'old shared trace')
'''


def real_or_mock_replay(command, *args, **kwargs):
    if len(command) < 2 or not str(command[1]).endswith('/rect-device.py'):
        return REAL_RUN(command, *args, **kwargs)
    assert kwargs['check']
    return subprocess.CompletedProcess(command, 0)


REAL_RUN = subprocess.run


class PerfettoCaseTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        (self.root / 'sessions').mkdir()
        (self.root / 'expected-receipts').write_text('1')
        executable = self.root / 'adb'
        executable.write_text('#!/usr/bin/env python3\n' + ADB_FIXTURE)
        executable.chmod(0o700)
        self.device = Device('fixture', executable=executable)

    def args(self, run):
        output = self.root / run
        output.mkdir()
        return SimpleNamespace(output=output, seconds=45, serial='fixture',
                               fixtures=self.root, provenance=self.root)

    def run_case(self, args):
        RUN.case(self.device, args, 0, RUN.CASES[0])

    def release(self, *args, **kwargs):
        result = real_or_mock_replay(*args, **kwargs)
        if str(args[0][1]).endswith('/rect-device.py'):
            (self.root / 'release').touch()
        return result

    def test_t2437_concurrent_same_case_keeps_independent_trace_outputs(self):
        (self.root / 'mode').write_text('success')
        runs = [self.args('first'), self.args('retry')]
        (self.root / 'expected-receipts').write_text(str(len(runs)))
        barrier = Barrier(len(runs))

        def replay(command, *args, **kwargs):
            if str(command[1]).endswith('/rect-device.py'):
                barrier.wait(timeout=10)
            return self.release(command, *args, **kwargs)

        with patch.object(subprocess, 'run', side_effect=replay), ThreadPoolExecutor(2) as workers:
            list(workers.map(self.run_case, runs))
        traces = [next(run.output.glob('*/power.pftrace')).read_bytes() for run in runs]
        self.assertEqual(len(set(traces)), len(runs))
        self.assertFalse((self.root / 'remote-paths').exists())
        self.assertEqual(list((self.root / 'sessions').iterdir()), [])
