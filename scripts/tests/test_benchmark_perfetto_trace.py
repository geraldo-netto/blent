"""T2437/T2438 exercise whole cases through a private fake ADB transport."""
from concurrent.futures import ThreadPoolExecutor
import json
from pathlib import Path
import subprocess
import tempfile
from threading import Barrier
import time
from types import SimpleNamespace
import unittest
from unittest.mock import patch

from test_benchmark_rect_power import RUN
from android_device import Device
import perfetto_trace as trace
from perfetto_service_state import trace_started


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
    print('shell_v1' if mode == 'legacy' else 'shell_v2')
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
    if mode == 'replay-error':
        sys.stdout.buffer.write(b'bytes already on original stdout')
        sys.stdout.flush()
        (root / 'buffered').touch()
    while not (root / 'finish').exists():
        time.sleep(.005)
    sys.stdout.buffer.write(name.encode())
    if mode == 'delay-exit':
        sys.stdout.flush()
        os.close(sys.stdout.fileno())
        (root / 'stdout-closed').touch()
        while not (root / 'exit-allowed').exists():
            time.sleep(.005)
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

    def test_t2438_failed_original_command_keeps_only_partial_trace(self):
        (self.root / 'mode').write_text('lost')
        args = self.args('lost-device')
        with patch.object(subprocess, 'run', side_effect=self.release):
            with self.assertRaises((RuntimeError, subprocess.CalledProcessError)):
                self.run_case(args)
        self.assertEqual(list(args.output.glob('*/power.pftrace')), [])
        partial = next(args.output.glob('*/power.pftrace.partial'))
        self.assertGreater(partial.stat().st_size, 0)
        failure = self.failure_receipt(args)
        intent = json.loads(next(args.output.glob('*/trace-start.json')).read_text())
        self.assertEqual(failure['session'], intent['session'])
        self.assertEqual(failure['error_type'], 'CalledProcessError')
        self.assertEqual(failure['returncode'], 1)

    def test_t2438_early_exit_never_starts_replay(self):
        (self.root / 'mode').write_text('early')
        args = self.args('early-exit')
        with patch.object(subprocess, 'run', side_effect=self.release):
            with self.assertRaisesRegex(RuntimeError, 'before.*readiness'):
                self.run_case(args)
        self.assertFalse((self.root / 'release').exists())
        self.assertEqual(list(args.output.glob('*/power.pftrace')), [])

        self.assertIn('before', self.failure_receipt(args)['error'])

    def failure_receipt(self, args):
        receipt, = args.output.glob('*/trace-failure.json')
        return json.loads(receipt.read_text())

    def wait_marker(self, name):
        deadline = time.monotonic() + 5
        while not (self.root / name).exists():
            if time.monotonic() >= deadline:
                self.fail(f'fake ADB did not reach {name}')
            time.sleep(.005)

    def test_t2438_stdout_eof_does_not_replace_original_exit_receipt(self):
        (self.root / 'mode').write_text('delay-exit')
        args = self.args('delayed-exit')
        with patch.object(subprocess, 'run', side_effect=self.release), ThreadPoolExecutor(1) as worker:
            pending = worker.submit(self.run_case, args)
            try:
                self.wait_marker('stdout-closed')
                self.assertFalse(pending.done())
                self.assertEqual(list(args.output.glob('*/power.pftrace')), [])
            finally:
                (self.root / 'exit-allowed').touch()
            pending.result(timeout=5)
        self.assertEqual(len(list(args.output.glob('*/power.pftrace'))), 1)
        self.assertEqual(list(args.output.glob('*/power.pftrace.partial')), [])

    def test_t2438_replay_failure_preserves_available_trace_bytes_and_error(self):
        (self.root / 'mode').write_text('replay-error')
        args = self.args('replay-failed')

        def fail_replay(command, *args, **kwargs):
            if str(command[1]).endswith('/rect-device.py'):
                self.wait_marker('buffered')
                raise subprocess.CalledProcessError(9, command)
            return REAL_RUN(command, *args, **kwargs)

        with patch.object(subprocess, 'run', side_effect=fail_replay):
            with self.assertRaises(subprocess.CalledProcessError) as failed:
                self.run_case(args)
        self.assertEqual(failed.exception.returncode, 9)
        self.assertEqual(list(args.output.glob('*/power.pftrace')), [])
        partial = next(args.output.glob('*/power.pftrace.partial'))
        self.assertEqual(partial.read_bytes(), b'bytes already on original stdout')
        self.assertEqual(self.failure_receipt(args)['returncode'], 9)

    def test_t2438_legacy_transport_cannot_start_a_trace(self):
        (self.root / 'mode').write_text('legacy')
        args = self.args('legacy-shell')
        with self.assertRaisesRegex(RuntimeError, 'requires the ADB shell_v2'):
            self.run_case(args)
        self.assertEqual(list((self.root / 'sessions').iterdir()), [])
        self.assertEqual(list(args.output.glob('*/power.pftrace')), [])

    def test_t2438_output_grant_caps_unaccepted_local_bytes(self):
        (self.root / 'mode').write_text('success')
        args = self.args('oversize')
        with patch.object(subprocess, 'run', side_effect=self.release), patch.object(trace, 'MAX_TRACE_BYTES', 8):
            with self.assertRaisesRegex(ValueError, 'trace.*byte grant|Perfetto output exceeds'):
                self.run_case(args)
        self.assertEqual(list(args.output.glob('*/power.pftrace')), [])
        self.assertEqual(next(args.output.glob('*/power.pftrace.partial')).stat().st_size, 8)
        self.assertEqual(self.failure_receipt(args)['error_type'], 'ValueError')

    def test_t2438_unstarted_session_cannot_launch_replay_and_local_client_reaps(self):
        (self.root / 'mode').write_text('unstarted')
        args = self.args('unstarted')
        processes = []
        start = trace.owned.start

        def remember_process(*args, **kwargs):
            process = start(*args, **kwargs)
            processes.append(process)
            return process

        with patch.object(trace, 'READY_SECONDS', .3), patch.object(trace.owned, 'start', side_effect=remember_process):
            with self.assertRaises((RuntimeError, TimeoutError)):
                self.run_case(args)
        self.assertFalse((self.root / 'release').exists())
        self.assertGreater(len(processes), 1)
        for process in processes:
            self.assertIsNotNone(process.returncode)
            self.assertTrue(process.stdout.closed)
        self.assertEqual(list(args.output.glob('*/power.pftrace')), [])


class PerfettoServiceStateTests(unittest.TestCase):
    def record(self, name, started):
        entry = b'\x22' + bytes([len(name)]) + name + (b'\x58\x01' if started else b'')
        return b'\x32' + bytes([len(entry)]) + entry

    def test_t2438_listing_requires_one_exact_started_session(self):
        support = b'\x38\x01'
        matches = self.record(b'blent-a', True)
        other = self.record(b'blent-ab', True)
        self.assertTrue(trace_started(support + other + matches, 'blent-a'))
        self.assertFalse(trace_started(support + other, 'blent-a'))
        self.assertFalse(trace_started(support + self.record(b'blent-a', False), 'blent-a'))
        with self.assertRaisesRegex(ValueError, 'duplicate Perfetto trace session name'):
            trace_started(support + matches + matches, 'blent-a')
        with self.assertRaisesRegex(RuntimeError, 'does not report individual'):
            trace_started(matches, 'blent-a')

    def test_t2438_malformed_readiness_evidence_is_never_accepted(self):
        good = b'\x38\x01' + self.record(b'blent-a', True)
        for end in range(3, len(good)):
            with self.subTest(length=end), self.assertRaises(ValueError):
                trace_started(good[:end], 'blent-a')
        for bad in (b'\x00', b'\x0b', b'\x80' * 10, b'\x80' * 9 + b'\x02',
                    b'\x0d\x00', b'\x30\x00', b'\x3a\x00', b'\x38\x00',
                    b'\x32\x04\x20\x01\x58\x01'):
            with self.subTest(data=bad.hex()), self.assertRaises(ValueError):
                trace_started(good + bad, 'blent-a')
        self.assertTrue(trace_started(good + b'\x09' + b'\x00' * 8 + b'\x0d' + b'\x00' * 4, 'blent-a'))
