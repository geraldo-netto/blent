"""Contracts for native benchmark provenance, ordering and build infrastructure."""
import hashlib
import importlib.util
import os
from pathlib import Path
import platform
import random
import subprocess
import sys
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


class ScratchCrateTests(unittest.TestCase):
    def test_t2278_builds_isolated_variants_with_the_requested_features(self):
        manifest = '''[package]
name = "native-fixture"
version = "0.0.0"
edition = "2021"
[features]
one = []
two = []
'''
        entry = 'fn main() { println!("{} {}", cfg!(feature = "one"), cfg!(feature = "two")); }'
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            inherited = root / 'inherited'
            with patch.dict(os.environ, {'CARGO_TARGET_DIR': str(inherited)}):
                for name, features, expected in [('baseline', ['one'], 'true false'),
                                                 ('candidate', ['two'], 'false true')]:
                    folder = root / name
                    source = NATIVE.prepare_crate(folder, manifest)
                    self.assertEqual((folder / 'Cargo.toml').read_text(), manifest)
                    (source / 'main.rs').write_text(entry)
                    binary = NATIVE.build_crate(folder, 'native-fixture', features=features, artifact='replay')
                    self.assertEqual(binary, folder / 'replay')
                    self.assertEqual(subprocess.check_output([binary], text=True).strip(), expected)
                    self.assertTrue((folder / 'target/release/native-fixture').is_file())
            self.assertFalse(inherited.exists())


    def test_t2278_runtime_benchmark_build_only_uses_the_current_queue(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory) / 'runtime'
            result = subprocess.run([sys.executable, BENCHMARKS / 'thread-ramp-runtime.py',
                                     '--output', output, '--build-only'], capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertTrue((output / 'build/target/release/blent-runtime-ramp').is_file())
            self.assertTrue((output / 'metadata.json').is_file())
            self.assertFalse((output / 'results.json').exists())
