"""T2043: encoder benchmarks compile the production FIFO reader module."""
import importlib.util
from pathlib import Path
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[2]


def load_probe(name):
    script = ROOT / 'scripts/benchmarks' / (name + '.py')
    spec = importlib.util.spec_from_file_location(name, script)
    probe = importlib.util.module_from_spec(spec)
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
