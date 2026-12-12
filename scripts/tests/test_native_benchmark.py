"""Contracts for native benchmark provenance, ordering and build infrastructure."""
import hashlib
import importlib.util
import os
from pathlib import Path
import platform
import subprocess
import tempfile
import unittest

BENCHMARKS = Path(__file__).resolve().parents[1] / 'benchmarks'
SPEC = importlib.util.spec_from_file_location('native_benchmark', BENCHMARKS / 'native_benchmark.py')
NATIVE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(NATIVE)


class ProvenanceTests(unittest.TestCase):
    def test_t2280_reports_actual_compiler_banners_and_processor_affinity(self):
        for compiler in ('cc', 'rustc'):
            with self.subTest(compiler=compiler):
                banner = subprocess.check_output([compiler, '--version'], text=True)
                self.assertTrue(banner.strip())
                self.assertEqual(NATIVE.compiler_version(compiler), banner)
        cpus = sorted(os.sched_getaffinity(0))
        self.assertEqual(NATIVE.host_provenance(), {'platform': platform.platform(), 'affinity': cpus})
        self.assertEqual(NATIVE.host_provenance('cpus'), {'platform': platform.platform(), 'cpus': cpus})

    def test_t2280_digests_exact_file_bytes_and_preserves_source_identity(self):
        with tempfile.TemporaryDirectory() as directory:
            first, second = [Path(directory) / name / 'source.c' for name in ('baseline', 'candidate')]
            values = [b'\x00\xff\r\n', b'\x00\xff\n']
            expected = {}
            for path, data in zip((first, second), values):
                path.parent.mkdir()
                path.write_bytes(data)
                expected[str(path)] = hashlib.sha256(data).hexdigest()
            self.assertEqual(NATIVE.source_hashes([first, second]), expected)
            self.assertEqual(NATIVE.source_hashes([]), {})
            with self.assertRaises(FileNotFoundError):
                NATIVE.sha256(Path(directory) / 'missing')
