"""T879/T2972: selected device arguments must reject malformed values before USB I/O."""
from pathlib import Path
import random
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]


class AccessorySelectionTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.directory = tempfile.TemporaryDirectory(prefix='blent-t879-selection-')
        cls.addClassCleanup(cls.directory.cleanup)
        cls.binary = Path(cls.directory.name) / 'selection'
        subprocess.run(['cc', '-std=c11', '-Wall', '-Wextra', '-Werror',
                        '-fsanitize=address,undefined', '-I' + str(ROOT / 'host/accessory'),
                        str(ROOT / 'scripts/tests/fixtures/aoa/selection.c'),
                        str(ROOT / 'host/accessory/contract.c'), '-o', str(cls.binary)],
                       check=True, timeout=30)

    def run_selection(self, values):
        return subprocess.run([self.binary, *values], capture_output=True, timeout=3)

    def test_t879_range_boundaries_round_trip(self):
        for values in [('1', '0', '65535'), ('127', '65535', '0'), ('7', '6353', '201')]:
            result = self.run_selection(values)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(result.stdout.decode().strip().split(), list(values))

    def test_t879_invalid_fields_reject_without_truncation(self):
        randomizer = random.Random(879)
        invalid = ['', '-1', '+1', ' 1', '1 ', '01', '1x', '1\n', '9' * 512]
        invalid += [str(randomizer.randrange(65536, 2**64)) for _ in range(32)]
        for index in range(3):
            for value in invalid:
                fields = ['7', '6353', '201']
                fields[index] = value
                self.assertEqual(self.run_selection(fields).returncode, 2, fields)

    def test_t879_address_rejects_zero_and_non_usb_range(self):
        for address in [0, 128, 255, 256, 65535]:
            self.assertEqual(self.run_selection([str(address), '6353', '201']).returncode, 2)

    def assert_rejected(self, values, message):
        result = self.run_selection(values)
        self.assertEqual(result.returncode, 2, (values, result.stdout, result.stderr))
        self.assertEqual(result.stdout, b'')
        self.assertEqual(result.stderr, b'USB probe failed: ' + message + b'\n', values)

    def test_t2972_canonical_targets_round_trip(self):
        for bus, ports in [('1', '1'), ('9', '10.100.2'), ('255', '.'.join(['255'] * 7))]:
            result = self.run_selection([bus, ports])
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(result.stdout.decode().split(), [bus, *ports.split('.')])

    def test_t2972_noncanonical_bus_and_every_port_reject(self):
        for value in ['01', '001', '00', '0255', '0' * 512 + '1']:
            with self.subTest(value=value[:8]):
                self.assert_rejected([value, '1'], b'noncanonical bus/port number')
                for index in range(7):
                    ports = ['1'] * 7
                    ports[index] = value
                    self.assert_rejected(['1', '.'.join(ports)], b'noncanonical bus/port number')
        self.assert_rejected(['1', '1.02'], b'noncanonical bus/port number')
        self.assert_rejected(['1.02', '1'], b'invalid bus suffix')

    def test_t2972_bus_and_port_suffix_names_syntax(self):
        self.assert_rejected(['1x', '1'], b'invalid bus suffix')
        for index in range(7):
            ports = ['1'] * 7
            ports[index] = '1x'
            self.assert_rejected(['1', '.'.join(ports)], b'invalid port separator')

    def test_t2972_bus_and_port_range_boundaries_keep_range_error(self):
        for value in ['0', '256', '9' * 512]:
            self.assert_rejected([value, '1'], b'bus/port outside 1..255')
            for ports in [value, '1.' + value, value + '.1']:
                self.assert_rejected(['1', ports], b'bus/port outside 1..255')

    def test_t2972_selection_suffix_names_syntax_not_range(self):
        for index in range(3):
            for value in ['7x', '7 ', '7\n', '0x', '7.1']:
                fields = ['7', '6353', '201']
                fields[index] = value
                self.assert_rejected(fields, b'numeric selection required')
            fields = ['7', '6353', '201']
            fields[index] = '65536'
            self.assert_rejected(fields, b'selection outside range')


if __name__ == '__main__':
    unittest.main()
