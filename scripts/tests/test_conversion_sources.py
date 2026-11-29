"""T576: isolated conversion builds measure exact current source bytes."""
import hashlib
import contextlib
import io
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / 'scripts/benchmarks'))
import conversion
import damage_regions


class ConversionSourcesTests(unittest.TestCase):
    def test_t576_conversion_build_hashes_exact_current_sources(self):
        with tempfile.TemporaryDirectory() as directory:
            folder = Path(directory) / 'build'
            binary, sources = conversion.build(folder)
            self.assertTrue(binary.is_file())
            self.assertIn('host/evdi/pixel_span.h', sources)
            for relative, digest in sources.items():
                data = (ROOT / relative).read_bytes()
                self.assertEqual((folder / Path(relative).name).read_bytes(), data)
                self.assertEqual(digest, hashlib.sha256(data).hexdigest())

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
            damage_regions.build(folder)
            for scale in (1, 4):
                for case in (0, 1, 4):
                    rows = damage_regions.run_pair(folder, 0, scale, case)
                    self.assertEqual(rows[0]['checksum'], rows[1]['checksum'])

    def test_t1839_damage_replay_rejects_revision_selection(self):
        with tempfile.TemporaryDirectory() as directory, contextlib.redirect_stderr(io.StringIO()):
            with patch.object(sys, 'argv', ['damage_regions', directory + '/out', '--baseline', 'not-a-revision']):
                with self.assertRaises(SystemExit) as failure:
                    damage_regions.main()
                self.assertEqual(failure.exception.code, 2)


if __name__ == '__main__':
    unittest.main()
