"""T2644: exact RGB quality and input-frame bounds."""
import importlib.util
import math
from pathlib import Path
import sys
import tempfile
import unittest

BENCHMARKS = Path(__file__).resolve().parents[1] / 'benchmarks'
sys.path.insert(0, str(BENCHMARKS))
SPEC = importlib.util.spec_from_file_location('rect_quality', BENCHMARKS / 'rect-quality.py')
QUALITY = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(QUALITY)
FRAME_BYTES = 1280 * 800 * 3


class RectQualityTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        root = Path(directory.name)
        self.reference = root / 'reference.rgb'
        self.candidate = root / 'candidate.rgb'

    def test_t2644_rgb_metrics_use_all_complete_frames(self):
        zero = bytes(FRAME_BYTES)
        self.reference.write_bytes(zero + zero)
        self.candidate.write_bytes(bytes([1]) * (FRAME_BYTES // 2) + bytes([15]) * (FRAME_BYTES // 2) + zero)
        result = QUALITY.compare(self.reference, self.candidate, 2)
        self.assertEqual(result['rgb_samples'], 2 * FRAME_BYTES)
        self.assertEqual(result['rgb_mse'], 56.5)
        self.assertEqual(result['rgb_psnr_db'], 10 * math.log10(255 * 255 / 56.5))
        self.assertEqual(result['maximum_channel_error'], 15)

    def test_t2644_either_rgb_input_rejects_truncation_and_trailing_bytes(self):
        for invalid, valid in ((self.reference, self.candidate), (self.candidate, self.reference)):
            valid.write_bytes(bytes(FRAME_BYTES))
            for length, message in ((FRAME_BYTES - 1, 'truncated'), (FRAME_BYTES + 1, 'unexpected')):
                with self.subTest(path=invalid, length=length):
                    invalid.write_bytes(bytes(length))
                    with self.assertRaisesRegex(ValueError, message):
                        QUALITY.compare(self.reference, self.candidate, 1)

    def test_t2645_largest_signed_differences_include_the_partial_final_block(self):
        black = bytes(FRAME_BYTES)
        white = bytes([255]) * FRAME_BYTES
        self.reference.write_bytes(black + white)
        self.candidate.write_bytes(white + black)
        result = QUALITY.compare(self.reference, self.candidate, 2)
        self.assertEqual(result['rgb_samples'], 2 * FRAME_BYTES)
        self.assertEqual(result['rgb_mse'], 255 * 255)
        self.assertEqual(result['rgb_psnr_db'], 0.0)
        self.assertEqual(result['maximum_channel_error'], 255)
