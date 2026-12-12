"""Contracts for native benchmark provenance, ordering and build infrastructure."""
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import platform
import random
import subprocess
import sys
from types import SimpleNamespace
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


class NativeCBuildTests(unittest.TestCase):
    def test_t2279_native_compiler_receives_ordered_flags_and_inputs(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source, helper, binary = [root / name for name in ('main.c', 'helper.c', 'measure')]
            source.write_text('#include <stdio.h>\nint helper(void);\n'
                              'int main(void) { printf("%d\\n", FIXTURE + helper()); }\n')
            helper.write_text('int helper(void) { return 7; }\n')
            flags = [*NATIVE.STRICT_C_FLAGS, '-std=c11', '-DFIXTURE=14']
            command = NATIVE.build_c(binary, [source, helper], flags=flags)
            self.assertEqual(command, ['cc', *flags, str(source), str(helper), '-o', str(binary)])
            self.assertEqual(subprocess.check_output([binary], text=True), '21\n')
            with self.assertRaisesRegex(ValueError, 'at least one source'):
                NATIVE.build_c(binary, [])

    def test_t2279_scalar_and_candidate_preserve_exact_conversion_checksums(self):
        with patch.object(sys, 'path', [str(BENCHMARKS), *sys.path]):
            spec = importlib.util.spec_from_file_location('conversion', BENCHMARKS / 'conversion.py')
            conversion = importlib.util.module_from_spec(spec)
            spec.loader.exec_module(conversion)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            args = SimpleNamespace(scalar=True, quick=False, large=False, native=False, trials=1, samples=2,
                                   output=root / 'results.json')
            case = (NATIVE.affinity()[:1], 1, 1, 1, 3, 1)
            build = conversion.build
            with patch.object(conversion, 'build',
                              lambda folder, scalar=False: build(folder, scalar=scalar, dimensions=(64, 48))):
                with patch.object(conversion, 'cases', return_value=iter([case])):
                    result = conversion.run(args, root)
            self.assertEqual(json.loads(args.output.read_text()), result)
            self.assertEqual([row['variant'] for row in result['trials']], ['scalar', 'candidate'])
            self.assertEqual([row['completed_samples'] for row in result['trials']], [2, 2])
            checksum, candidate = [row['lanes'][0]['checksum'] for row in result['trials']]
            self.assertRegex(checksum, '^[0-9a-f]{16}$')
            self.assertEqual(candidate, checksum)
            original = BENCHMARKS.parents[1] / 'host/evdi/conversion.c'
            self.assertEqual(result['sources']['candidate']['host/evdi/conversion.c'],
                             hashlib.sha256(original.read_bytes()).hexdigest())


class RuntimeReuseTests(unittest.TestCase):
    def test_t2260_runtime_build_only_never_executes_a_reused_benchmark(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory)
            (output / 'metadata.json').write_text('{}\n')
            binary = output / 'build/target/release/blent-runtime-ramp'
            binary.parent.mkdir(parents=True)
            binary.write_text('#!/bin/sh\nexit 9\n')
            binary.chmod(0o700)
            result = subprocess.run([sys.executable, BENCHMARKS / 'thread-ramp-runtime.py',
                                     '--output', output, '--build-only'], capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertFalse((output / 'results.json').exists())


class MeasurementTests(unittest.TestCase):
    def test_t2260_shared_linux_measurement_module(self):
        manifest = '''[package]
name = "native-measurement-fixture"
version = "0.0.0"
edition = "2021"
[dependencies]
libc = "0.2"
'''
        with tempfile.TemporaryDirectory() as directory:
            folder = Path(directory)
            source = NATIVE.prepare_crate(folder, manifest)
            (source / 'main.rs').write_text('mod native_measurement;\nfn main() {}\n')
            result = subprocess.run(['cargo', 'test', '--offline', '--target-dir', folder / 'target'],
                                    cwd=folder, capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertIn('3 passed', result.stdout)
