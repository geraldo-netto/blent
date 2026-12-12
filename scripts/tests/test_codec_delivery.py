"""Codec fixture and measurement regressions."""
import hashlib
import json
from pathlib import Path
import struct
import sys
import tempfile
import unittest
from unittest.mock import patch

from test_benchmark_codec_artifacts import ARTIFACTS, FIXTURES, HOST, MATCH, fixture, load
import codec_fixtures


class CodecDeliveryTests(unittest.TestCase):
    def test_t2325_late_failure_preserves_destination_and_retry(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'fixture'
            meta = dict(width=16, height=16, fps=30, frames=2)
            with self.assertRaises(ValueError):
                FIXTURES.write_fixture(path, 'video/avc', meta, b'cfg', [b'good', bytes(8388609)])
            self.assertFalse(path.exists())
            FIXTURES.write_fixture(path, 'video/avc', meta, b'cfg', [b'a', b'b'])
            saved = path.read_bytes()
            with self.assertRaises(FileExistsError):
                FIXTURES.write_fixture(path, 'video/avc', meta, b'cfg', [b'x', b'y'])
            self.assertEqual(path.read_bytes(), saved)
