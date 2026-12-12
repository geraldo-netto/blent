"""T2043: encoder benchmarks compile the production FIFO reader module."""
import hashlib
import importlib.util
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch


ROOT = Path(__file__).resolve().parents[2]


def load_probe(name):
    script = ROOT / 'scripts/benchmarks' / (name + '.py')
    spec = importlib.util.spec_from_file_location(name, script)
    probe = importlib.util.module_from_spec(spec)
    with patch.object(sys, 'path', [str(script.parent), *sys.path]):
        spec.loader.exec_module(probe)
    return probe


class EncoderBenchmarkSourceTest(unittest.TestCase):
    def assert_production_reader(self, source_directory, reader_name):
        self.assertEqual((source_directory / reader_name).read_bytes(),
                         (ROOT / 'host/src/encoder_io.rs').read_bytes())
        self.assertEqual((source_directory / 'encoder_fifo.rs').read_bytes(),
                         (ROOT / 'host/src/encoder_fifo.rs').read_bytes())
        self.assertIn('inproc-encoder = []',
                      (source_directory.parent / 'Cargo.toml').read_text())

    def test_t2043_readiness_uses_current_reader_module_for_both_current_controls(self):
        readiness = load_probe('readiness')
        with tempfile.TemporaryDirectory() as output:
            for variant in ('candidate', 'reader-only'):
                with self.subTest(variant=variant):
                    directory = Path(output) / variant
                    readiness.prepare(directory, variant)
                    self.assert_production_reader(directory / 'src', 'reader.rs')

    def test_t2043_raw_input_uses_current_reader_module(self):
        raw_input = load_probe('raw-input')
        with tempfile.TemporaryDirectory() as output:
            directory = Path(output) / 'raw-input'
            raw_input.prepare(directory)
            self.assert_production_reader(directory / 'src', 'encoder_io.rs')

    def test_t2064_single_file_baselines_retain_the_original_bytes(self):
        for probe, digest in (
            ('timing-rust', '5703cc650c56df50dd5e06ae7467b38e7f808c106d045ec8e2fc5d9d356f687d'),
            ('raw-input', '8bf28f59eaadef267741f20f554ba7e27c4f2d92284f61d48fb6cf679c0eae72'),
            ('fake-tablet', '264b3f0c1439c3d47fb3a7763ba10fef54c849543946b0766444ddba4412613d'),
        ):
            with self.subTest(probe=probe):
                blob = load_probe(probe).BASE
                data = subprocess.check_output(['git', 'cat-file', 'blob', blob], cwd=ROOT)
                self.assertEqual(hashlib.sha256(data).hexdigest(), digest)

    def test_t2064_readiness_baseline_retains_original_reader_and_writer(self):
        readiness = load_probe('readiness')
        for path, digest in (
            ('host/src/encoder_io.rs', 'a26bcad05b0c8313d744fd54e8057663e23c5d4bac8a49cda871230c27febc79'),
            ('host/evdi/fifo_writer.c', '01eeec362ddc97d37d2fa6ad3ba84d71197477000c16cb4ff7ca19809ca3fc02'),
            ('host/evdi/fifo_writer.h', 'a3250e9f7a8214054be0447640d49cd040e366d942803d346e59ed392ce21078'),
        ):
            with self.subTest(path=path):
                data = readiness.source('baseline', path)
                self.assertEqual(hashlib.sha256(data).hexdigest(), digest)

    def test_t2086_relative_build_directory_uses_the_same_cargo_target(self):
        for name, variant, binary in (
            ('timing-rust', ('baseline',), 'blent-timing-replay'),
            ('readiness', ('baseline',), 'blent-readiness-bench'),
            ('raw-input', (), 'blent-raw-input-bench'),
        ):
            with self.subTest(name=name), tempfile.TemporaryDirectory(dir=Path.cwd()) as output:
                def cargo(command, *, cwd, check):
                    self.assertTrue(check)
                    directory = Path(command[command.index('--target-dir') + 1])
                    self.assertEqual(directory, (cwd / 'target').resolve())
                    target = cwd / directory / 'release' / binary
                    target.parent.mkdir(parents=True)
                    target.write_bytes(b'compiled')

                probe = load_probe(name)
                real_run = subprocess.run

                def run(cmd, **kwargs):
                    if cmd[0] == 'cargo':
                        return cargo(cmd, **kwargs)
                    return real_run(cmd, **kwargs)

                with patch.object(subprocess, 'run', side_effect=run):
                    built = probe.build(Path(output).relative_to(Path.cwd()) / 'trial', *variant)
                self.assertEqual(built.read_bytes(), b'compiled')

    def test_t2087_timing_candidate_build_uses_current_summary(self):
        timing = load_probe('timing-rust')

        def compile_candidate(command, *, cwd, check):
            self.assertTrue(check)
            self.assertEqual((cwd / 'src/latency_summary.rs').read_bytes(),
                             (ROOT / 'host/src/latency_summary.rs').read_bytes())
            directory = Path(command[command.index('--target-dir') + 1])
            self.assertEqual(directory, (cwd / 'target').resolve())
            binary = directory / 'release/blent-timing-replay'
            binary.parent.mkdir(parents=True)
            binary.touch()

        with tempfile.TemporaryDirectory() as output:
            with patch.object(subprocess, 'run', side_effect=compile_candidate):
                timing.build(Path(output), 'candidate')
