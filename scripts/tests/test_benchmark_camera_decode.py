"""T2402: only complete camera replay frames consume hashing and timing evidence."""
import hashlib
import io
from pathlib import Path
import sys
from types import SimpleNamespace
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'benchmarks'))
import camera_decode


class FragmentedOutput(io.BytesIO):
    def __init__(self, content, fragment):
        super().__init__(content)
        self.fragment = fragment
        self.storage = []

    def read(self, size):
        raise AssertionError('camera replay must fill its admitted reusable frame buffer')

    def readinto(self, target):
        self.storage.append((id(target.obj), len(target.obj)))
        return super().readinto(target[:self.fragment])


def collect(output, size, received, digest):
    process = SimpleNamespace(stdout=output, pid=-1)
    camera_decode.read_frames(process, size, received, [], digest)


class CameraReadbackTests(unittest.TestCase):
    def test_t2402_short_reads_reuse_one_bounded_buffer_and_keep_the_exact_digest(self):
        raw = bytes(range(96))
        expected = hashlib.sha256(raw).digest()
        for fragment in (1, 3, 5, 15, 16, 25):
            with self.subTest(fragment=fragment), FragmentedOutput(raw, fragment) as output:
                received = []
                digest = hashlib.sha256()
                collect(output, 16, received, digest)
                self.assertEqual(len(received), 6)
                self.assertEqual(digest.digest(), expected)
                self.assertEqual(len({identity for identity, _ in output.storage}), 1)
                self.assertEqual({size for _, size in output.storage}, {16})

    def test_t2402_truncation_cannot_enter_the_digest_or_frame_receipt(self):
        complete = bytes(range(16))
        for tail in range(1, len(complete)):
            with self.subTest(tail=tail), io.BytesIO(complete + b'x' * tail) as output:
                received = []
                digest = hashlib.sha256()
                with self.assertRaisesRegex(ValueError, 'truncated camera frame'):
                    collect(output, len(complete), received, digest)
                self.assertEqual(len(received), 1)
                self.assertEqual(digest.digest(), hashlib.sha256(complete).digest())

    def test_t2402_empty_stream_keeps_an_empty_digest_and_no_frame_times(self):
        received = []
        digest = hashlib.sha256()
        with io.BytesIO() as output:
            collect(output, 16, received, digest)
        self.assertEqual(received, [])
        self.assertEqual(digest.digest(), hashlib.sha256(b'').digest())
