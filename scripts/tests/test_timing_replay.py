"""T2042: the JVM replay compares cached and scan paths from current FrameTiming."""
import importlib.util
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch


SCRIPT = Path(__file__).resolve().parents[1] / 'benchmarks/timing-kotlin.py'
SPEC = importlib.util.spec_from_file_location('timing_kotlin', SCRIPT)
REPLAY = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(REPLAY)


class TimingReplayTest(unittest.TestCase):
    def test_t2042_current_sources_supply_both_variants(self):
        def generate(folder, variant, _classpath):
            REPLAY.prepare(folder, variant)
            return folder / 'timing.jar'

        with tempfile.TemporaryDirectory() as output:
            directory = Path(output)
            invocation = [str(SCRIPT), '--directory', output, '--output',
                          str(directory / 'result.json'), '--build-only']
            with patch.object(REPLAY.sys, 'argv', invocation), patch.object(REPLAY, 'build', generate):
                with patch.object(REPLAY.kotlin, 'artifact', return_value='unused'):
                    REPLAY.main()
            self.assertEqual({path.name for path in directory.iterdir()}, {'cached', 'scan'})
            current = (REPLAY.ROOT / REPLAY.SOURCE).read_text()
            self.assertEqual((directory / 'cached/VideoTiming.kt').read_text(), current)
            scan = (directory / 'scan/VideoTiming.kt').read_text()
            self.assertNotIn('private val lookup', scan)
            self.assertIn('if (valid[i] && arrivalSeq[i] == seq) return i', scan)
