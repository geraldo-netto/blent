"""Contracts for native benchmark provenance, ordering and build infrastructure."""
import hashlib
import importlib.util
import os
from pathlib import Path
import platform
import random
import subprocess
import tempfile
import unittest
from unittest.mock import patch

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


class TrialReportTests(unittest.TestCase):
    def test_t2281_seed_stream_and_alternating_pair_order(self):
        capacities = [1, 2, 4, 8, 12, 16, 24, 32]
        randomizer = random.Random(405389)
        self.assertEqual(NATIVE.shuffled_order(capacities, randomizer), [1, 2, 8, 16, 4, 24, 32, 12])
        self.assertEqual(NATIVE.shuffled_order(capacities, randomizer), [2, 32, 12, 1, 24, 8, 4, 16])
        self.assertEqual(capacities, [1, 2, 4, 8, 12, 16, 24, 32])
        pair = ('baseline', 'candidate')
        for index in range(4):
            self.assertEqual(NATIVE.alternating_order(pair, index, forward_on_even=True),
                             list(pair[::1 if index % 2 == 0 else -1]))
            self.assertEqual(NATIVE.alternating_order(pair, index, forward_on_even=False),
                             list(pair[::1 if index % 2 else -1]))
        self.assertEqual(NATIVE.alternating_order([], 0, forward_on_even=False), [])

    def test_t2281_interrupted_publish_preserves_the_previous_snapshot_and_symlink(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            report, link = root / 'results.json', root / 'latest.json'
            link.symlink_to(report.name)
            NATIVE.persist_report(link, {'trials': [1]})
            report.chmod(0o640)
            with patch.object(Path, 'replace', side_effect=KeyboardInterrupt):
                with self.assertRaises(KeyboardInterrupt):
                    NATIVE.persist_report(link, {'trials': [1, 2]})
            self.assertEqual(report.read_text(), '{\n  "trials": [\n    1\n  ]\n}\n')
            self.assertEqual(set(root.iterdir()), {report, link})
            NATIVE.persist_report(link, {'trials': [1, 2]})
            self.assertEqual(link.read_text(), '{\n  "trials": [\n    1,\n    2\n  ]\n}\n')
            self.assertTrue(link.is_symlink())
            self.assertEqual(report.stat().st_mode & 0o777, 0o640)
