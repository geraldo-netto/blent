"""T576: exact-revision conversion builds run outside the source tree."""
import hashlib
import contextlib
import io
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / 'scripts/benchmarks'))
import conversion
import damage_regions


class ConversionSourcesTests(unittest.TestCase):
    def test_t576_current_and_pre_header_revisions_compile_in_clean_directories(self):
        for revision in [None, 'HEAD', 'd1de64a']:
            with self.subTest(revision=revision), tempfile.TemporaryDirectory() as directory:
                folder = Path(directory) / 'build'
                binary, sources = conversion.build(folder, revision)
                self.assertTrue(binary.is_file())
                for relative, digest in sources.items():
                    data = (subprocess.check_output(['git', 'show', f'{revision}:{relative}'], cwd=ROOT)
                            if revision else (ROOT / relative).read_bytes())
                    self.assertEqual((folder / Path(relative).name).read_bytes(), data)
                    self.assertEqual(digest, hashlib.sha256(data).hexdigest())
                self.assertEqual((folder / 'pixel_span.h').exists(), revision != 'd1de64a')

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
