"""T1719: finite progress, explicit stalls and original native owner cleanup."""
from pathlib import Path
import os
import subprocess
import sys
import tempfile
import unittest

MUTATION = Path(__file__).resolve().parents[1] / 'mutation'
sys.path.insert(0, str(MUTATION))
from monitor import Progress, supervise


class NativeProgressTest(unittest.TestCase):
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
from monitor import supervise
print(json.dumps(supervise([sys.executable, '-c', sys.argv[1], sys.argv[2]], Path.cwd(),
                           dict(os.environ), Path('worker.log'), .01)))
'''
        for mode in ('stall', 'cancel'):
            with self.subTest(mode=mode), tempfile.TemporaryDirectory() as directory:
                result = subprocess.run([sys.executable, '-c', driver, worker, mode], cwd=directory,
                                        env=dict(os.environ, PYTHONPATH=str(MUTATION)), capture_output=True)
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
