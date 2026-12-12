"""T2269: verify the disposable worker build before making device changes."""
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

RUNNER = Path(__file__).resolve().parents[1] / 'benchmarks/worker-native-tests.py'


class WorkerNativeBenchmarkTest(unittest.TestCase):
    def test_t2269_optimized_runner_rejects_mismatched_apk_before_adb(self):
        with tempfile.TemporaryDirectory() as path:
            project = Path(path)
            build = project / 'android/app/build/outputs/apk/debug'
            build.mkdir(parents=True)
            (build / 'app-debug.apk').write_bytes(b'wrong APK bytes')
            (project / 'worker-provenance.json').write_text(json.dumps(
                dict(package='com.blent.workertest', apk_sha256='0' * 64)))
            output = project / 'observations'
            result = subprocess.run([sys.executable, '-O', str(RUNNER), '--adb', str(project / 'adb'),
                                     '--serial', 'fixture', '--project', str(project), '--output', str(output)],
                                    capture_output=True, text=True, timeout=5)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn('worker APK digest differs from provenance', result.stderr)
            self.assertFalse(output.exists())
