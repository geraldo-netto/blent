"""T1719: finite progress, explicit stalls and original native owner cleanup."""
from pathlib import Path
import os
import signal
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

SCRIPTS = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(SCRIPTS))
import native_supervision
from native_supervision import Progress, supervise


class NativeProgressTest(unittest.TestCase):
    def test_t2711_log_failure_after_observed_exit_does_not_retire_reaped_pid(self):
        def wait_for_exit(child, _delay, _cancel):
            self.assertEqual(child.wait(), 17)
            return child.returncode

        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            with patch.object(native_supervision, 'wait_for_checkpoint', side_effect=wait_for_exit), \
                    patch.object(Progress, 'read', side_effect=OSError('checkpoint read failed')), \
                    patch.object(native_supervision, 'terminate') as retire:
                with self.assertRaisesRegex(OSError, 'checkpoint read failed'):
                    supervise([sys.executable, '-c', 'raise SystemExit(17)'],
                              root, os.environ, root / 'worker.log', .01)
                retire.assert_not_called()

    @unittest.skipUnless(sys.platform == 'linux', 'Linux native ownership fixture')
    def test_t2711_log_failure_still_retires_original_live_child(self):
        wait_for_checkpoint = native_supervision.wait_for_checkpoint

        def finish_owned_child(child):
            if child.returncode is None:
                child.kill()
                child.wait()

        def keep_owned_child(child, delay, cancel):
            self.addCleanup(finish_owned_child, child)
            return wait_for_checkpoint(child, delay, cancel)

        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            with patch.object(native_supervision, 'wait_for_checkpoint', side_effect=keep_owned_child), \
                    patch.object(Progress, 'read', side_effect=OSError('checkpoint read failed')), \
                    patch.object(native_supervision, 'terminate', wraps=native_supervision.terminate) as retire:
                with self.assertRaisesRegex(OSError, 'checkpoint read failed'):
                    supervise([sys.executable, '-c', 'import threading; threading.Event().wait()'],
                              root, os.environ, root / 'worker.log', .01)
                retire.assert_called_once()
                self.assertEqual(retire.call_args.args[0].returncode, -signal.SIGKILL)

    def test_t2419_packaging_and_benchmarks_use_shared_supervision(self):
        driver = '''
from importlib import import_module
from pathlib import Path
import os, sys

sys.path.insert(0, sys.argv[1])
supervise = import_module(sys.argv[2]).supervise
owner = Path(sys.modules[supervise.__module__].__file__).resolve()
log = Path(sys.argv[2] + '.log')
outcome = supervise([sys.executable, '-c', 'print("BLENT_PROGRESS 9")'],
                    Path.cwd(), os.environ, log, .01)
for value in (owner.parent, outcome['status'], outcome['code'], outcome['progress']['completed']):
    print(value)
'''
        consumers = ((SCRIPTS.parent / 'packaging/appimage', 'ffmpeg_bundle'),
                     (SCRIPTS / 'benchmarks', 'conversion'),
                     (SCRIPTS / 'benchmarks', 'damage_replay'))
        with tempfile.TemporaryDirectory() as directory:
            for location, name in consumers:
                with self.subTest(consumer=name):
                    result = subprocess.run([sys.executable, '-I', '-c', driver, str(location), name],
                                            cwd=directory, capture_output=True, text=True, check=True)
                    self.assertEqual(result.stdout.splitlines(), [str(SCRIPTS), 'completed', '0', '9'])
                    self.assertEqual((Path(directory) / f'{name}.log').read_bytes(), b'BLENT_PROGRESS 9\n')

    def test_t1860_generated_campaign_counts_only_completed_mutant_records(self):
        progress = Progress()
        progress.feed(b'Found 5 mutants to test\n INFO tick\n')
        for status in ('caught', 'MISSED', 'unviable', 'TIMEOUT'):
            progress.feed(f'{status}   src/lib.rs:1:4: replace guard in 0s build + 1s test\n'.encode())
        progress.feed(b'5 mutants tested in 7s: 2 caught\n')
        self.assertEqual(progress.snapshot()['mutant_records'], 4)

    def test_t1719_only_complete_semantic_records_count(self):
        p = Progress()
        p.feed(b'tick\nBLENT_PRO')
        self.assertEqual(p.completed, 0)
        p.feed(b'GRESS 8\nBLENT_PROGRESS 3\nBLENT_PROGRESS 8\n')
        p.feed(b'x'*6000 + b'BLENT_STALLED false')
        p.feed(b' tail\nBLENT_STALLED \n')
        self.assertEqual(p.snapshot(), dict(completed=8, test_records=0, mutant_records=0, stage=''))
        self.assertEqual(p.stall, '')
        p.feed(b'test policy ... ok\nBLENT_STALLED invariant failed\n')
        self.assertEqual(p.stage, 'test policy ... ok')
        p.feed(b'test_example (fixtures.Test) ... ok\n')
        self.assertEqual(p.case_records, 2)
        self.assertEqual(p.stall, 'invariant failed')

    @unittest.skipUnless(sys.platform == 'linux', 'Linux native ownership fixture')
    def test_t1719_stall_and_cancellation_reap_original_and_release_descendant(self):
        # A private lock outlives the parent if its detached child survives.
        import fcntl
        worker = '''
import fcntl, os, signal, sys
lock = open('held', 'w')
fcntl.flock(lock, fcntl.LOCK_EX)
if os.fork() == 0:
    os.setsid()
    signal.pause()
elif sys.argv[1] == 'stall':
    print('BLENT_STALLED no remaining producer', flush=True)
    signal.pause()
else:
    os.kill(os.getppid(), signal.SIGTERM)
    signal.pause()
'''
        driver = '''
from pathlib import Path
import json, os, sys
from native_supervision import supervise
print(json.dumps(supervise([sys.executable, '-c', sys.argv[1], sys.argv[2]], Path.cwd(),
                           dict(os.environ), Path('worker.log'), .01)))
'''
        for mode in ('stall', 'cancel'):
            with self.subTest(mode=mode), tempfile.TemporaryDirectory() as directory:
                result = subprocess.run([sys.executable, '-c', driver, worker, mode], cwd=directory,
                                        env=dict(os.environ, PYTHONPATH=str(SCRIPTS)), capture_output=True)
                if mode == 'stall':
                    import json
                    self.assertEqual(result.returncode, 0, result.stderr)
                    self.assertEqual(json.loads(result.stdout)['status'], 'stalled')
                else:
                    self.assertNotEqual(result.returncode, 0)
                    self.assertIn(b'cancelled', result.stderr)
                with (Path(directory)/'held').open() as lock:
                    fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)

    def test_t1719_silent_work_succeeds_and_preserves_machine_stdout(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            with (root/'data').open('wb') as data:
                result = supervise([sys.executable, '-c', 'import time; time.sleep(.04); print(7)'],
                                   root, dict(os.environ), root/'stderr', .01, stdout=data)
            self.assertEqual(result['code'], 0)
            self.assertEqual(result['progress']['completed'], 0)
            self.assertEqual((root/'data').read_bytes(), b'7\n')
            self.assertEqual((root/'stderr').read_bytes(), b'')
