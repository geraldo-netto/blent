"""Kotlin dependency cache and download byte-bound checks."""
import hashlib
import io
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import kotlin


class KotlinDependencyCacheTest(unittest.TestCase):
    coordinate = 'fixture/kotlin.jar'

    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.cache = Path(temporary.name)
        self.jar = self.cache / 'kotlin.jar'

    def test_t2421_oversized_cached_dependency_is_rejected_even_with_matching_digest(self):
        data = bytes(range(65))
        self.jar.write_bytes(data)
        with patch.object(kotlin, 'MAX_ARTIFACT_BYTES', 64):
            with self.assertRaisesRegex(ValueError, 'exceeds .*limit'):
                kotlin.artifact(self.cache, self.coordinate, hashlib.sha256(data).hexdigest())

    def test_t2421_download_and_warm_verification_agree_at_byte_limit(self):
        data = bytes(range(64))
        expected = hashlib.sha256(data).hexdigest()
        with patch.object(kotlin, 'MAX_ARTIFACT_BYTES', len(data)), \
                patch.object(kotlin.urllib.request, 'urlopen', return_value=io.BytesIO(data)) as download:
            self.assertEqual(kotlin.artifact(self.cache, self.coordinate, expected), str(self.jar))
            self.assertEqual(kotlin.artifact(self.cache, self.coordinate, expected), str(self.jar))
            download.assert_called_once()
        self.assertEqual(self.jar.read_bytes(), data)
        self.assertEqual(list(self.cache.iterdir()), [self.jar])
        self.jar.write_bytes(b'changed' + data[7:])
        with self.assertRaisesRegex(ValueError, 'checksum mismatch'):
            kotlin.artifact(self.cache, self.coordinate, expected)

    def test_t2421_bad_downloads_leave_no_published_or_private_file(self):
        for data, digest, error in ((b'wrong', hashlib.sha256(b'right').hexdigest(), 'checksum mismatch'),
                                    (bytes(65), hashlib.sha256(bytes(65)).hexdigest(), 'exceeds .*limit')):
            with self.subTest(error=error), patch.object(kotlin, 'MAX_ARTIFACT_BYTES', 64), \
                    patch.object(kotlin.urllib.request, 'urlopen', return_value=io.BytesIO(data)):
                with self.assertRaisesRegex(ValueError, error):
                    kotlin.artifact(self.cache, self.coordinate, digest)
                self.assertEqual(list(self.cache.iterdir()), [])
