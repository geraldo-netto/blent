"""T829: generated replay must retain the decoder diagnostics implementation."""
from pathlib import Path
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / 'scripts/benchmarks'))
import android_project as project


class DecoderDiagnosticsDependencyTest(unittest.TestCase):
    def test_t829_generated_decoder_has_its_diagnostics_dependency(self):
        with tempfile.TemporaryDirectory() as folder:
            output = project.prepare(Path(folder) / 'project', 'com.blent.decoderbench.candidate')
            path = output / 'app/src/main/java/DecoderDiagnostics.kt'
            self.assertTrue(path.is_file(), 'T829: generated decoder cannot resolve diagnostics types')
            self.assertEqual(path.read_bytes(), (project.SOURCE / path.name).read_bytes())


if __name__ == '__main__':
    unittest.main()
