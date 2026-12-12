"""T576: isolated conversion builds measure exact current source bytes."""
import hashlib
import contextlib
import json
import subprocess
import io
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / 'scripts/benchmarks'))
import conversion
import damage_replay


class ConversionSourcesTests(unittest.TestCase):
    def test_t576_conversion_build_hashes_exact_current_sources(self):
        with tempfile.TemporaryDirectory() as directory:
            folder = Path(directory) / 'build'
            binary, sources = conversion.build(folder)
            self.assertTrue(binary.is_file())
            raw = subprocess.check_output([binary, '1', '1', '1', '3', '3', '1'], text=True)
            lane, = json.loads(raw)['lanes']
            self.assertGreater(lane['damage_p50_ns'], 0)
            self.assertNotIn('lock_wait_p99_ns', lane, 'T1844: separate lock wait is unmeasured')
            self.assertIn('host/evdi/pixel_span.h', sources)
            for relative, digest in sources.items():
                data = (ROOT / relative).read_bytes()
                self.assertEqual((folder / Path(relative).name).read_bytes(), data)
                self.assertEqual(digest, hashlib.sha256(data).hexdigest())

    def test_t1841_conversion_measures_every_completed_lane_sample(self):
        with tempfile.TemporaryDirectory() as temporary:
            binary, _ = conversion.build(Path(temporary) / 'build', dimensions=(128, 64))
            row = conversion.measure(binary, [min(os.sched_getaffinity(0))], 2, 1, 1, 3, 1, 19)
            self.assertEqual(row['completed_samples'], 38)
            self.assertEqual(len(row['lanes']), 2)

    def test_t1841_incomplete_replay_cannot_publish_a_result(self):
        with tempfile.TemporaryDirectory() as temporary:
            binary = Path(temporary) / 'partial'
            binary.write_text("#!/bin/sh\necho 'BLENT_PROGRESS 1' >&2\necho '{}'\n")
            binary.chmod(0o700)
            with self.assertRaisesRegex(ValueError, 'completed 1 of 2'):
                conversion.measure(binary, [min(os.sched_getaffinity(0))], 1, 1, 1, 3, 1, 2)

    def test_t1840_conversion_rejects_historical_cli_without_starting_replay(self):
        with tempfile.TemporaryDirectory() as directory:
            args = ['conversion', '--baseline', 'missing', '--output', directory + '/output.json']
            with patch.object(sys, 'argv', args), patch.object(conversion, 'run') as run:
                with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit) as failure:
                    conversion.main()
                self.assertEqual(failure.exception.code, 2)
                run.assert_not_called()

    def test_t576_current_damage_replays_match_pixels_for_rows_and_spans(self):
        with tempfile.TemporaryDirectory() as directory:
            folder = Path(directory)
            damage_replay.build('damage_regions', folder)
            for scale in (1, 4):
                for case in (0, 1, 4):
                    rows = damage_replay.pair(folder, 0, scale, case, 'damage_regions')
                    self.assertEqual(rows[0]['checksum'], rows[1]['checksum'])

    def test_t1839_damage_replay_rejects_revision_selection(self):
        with tempfile.TemporaryDirectory() as directory, contextlib.redirect_stderr(io.StringIO()):
            with patch.object(sys, 'argv', ['damage_regions', directory + '/out', '--baseline', 'not-a-revision']):
                with self.assertRaises(SystemExit) as failure:
                    damage_replay.main('damage_regions')
                self.assertEqual(failure.exception.code, 2)


if __name__ == '__main__':
    unittest.main()
