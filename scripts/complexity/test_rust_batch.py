"""T2730 source receipts settle in bounded, ordered batches."""
import io
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

import rust_source as source


def response(*frames):
    header = source.MAGIC + struct.pack('>I', len(frames))
    return header + b''.join(struct.pack('>II', ordinal, len(payload)) + payload
                             for ordinal, payload in frames)


EMPTY = b'{"version":1,"records":[]}'


class RustBatchTest(unittest.TestCase):
    def test_t2730_records_keep_original_unit_positions_and_attributes(self):
        records = [('crate/src/first.rs', '#[cfg(test)]\nfn same(){}'),
                   ('crate/src/second.rs', '\ufeff// č 🦀\nfn same(){}'),
                   ('crate/src/empty.rs', '')]
        results = list(source.batch_records(records))
        self.assertEqual([path for path, _ in results], [path for path, _ in records])
        self.assertTrue(results[0][1][0].test_only)
        second, = results[1][1]
        code = records[1][1].encode()
        self.assertEqual(code[second.start:second.end], b'fn same(){}')
        self.assertFalse(second.test_only)
        self.assertEqual(results[2][1], ())

    def test_t2730_malformed_later_source_never_delivers_an_earlier_row(self):
        owner = source.batch_records([('good.rs','fn good(){}'), ('second.rs','fn broken(')])
        with self.assertRaisesRegex(ValueError, 'second.rs') as error:
            next(owner)
        self.assertIn('rust parse error: source 1:', str(error.exception))

    def test_t2730_native_limits_and_exact_request_eof(self):
        magic = source.MAGIC
        one = struct.pack('>I', 1)
        for malformed in (magic + struct.pack('>I', source.UNIT_COUNT+1),
                          magic + one + struct.pack('>I', source.UNIT_BYTES+1),
                          magic + one + struct.pack('>I', 8) + b'f',
                          magic + one + struct.pack('>I', 0) + b'extra'):
            result = subprocess.run([str(source.executable())], input=malformed, capture_output=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn(b'rust parse error:', result.stderr)

    def test_t2730_response_rejects_misattribution_truncation_and_unfunded_bytes(self):
        batch = [('a.rs', b''), ('b.rs', b'')]
        good = response((0, EMPTY), (1, EMPTY))
        self.assertEqual(source.read_response(io.BytesIO(good), batch), [('a.rs', ()), ('b.rs', ())])
        for corrupt in (response((1, EMPTY), (0, EMPTY)), good[:-1], good + b'x',
                        source.MAGIC + struct.pack('>III', 2, 0, source.RESULT_BYTES+1)):
            with self.assertRaises(ValueError):
                source.read_response(io.BytesIO(corrupt), batch)

    def test_t2730_nonzero_process_exit_invalidates_all_its_records(self):
        payload = response((0, EMPTY))
        script = f'import sys; sys.stdout.buffer.write({payload!r}); sys.exit(6)'
        with tempfile.TemporaryFile() as diagnostics, subprocess.Popen(
                [sys.executable, '-c', script], stdout=subprocess.PIPE, stderr=diagnostics) as child:
            with self.assertRaisesRegex(ValueError, 'process failed'):
                source.receipt(child, [('a.rs', b'')], diagnostics)
            self.assertEqual(child.returncode, 6)

    def test_t2730_cancellation_reaps_the_original_parser(self):
        script = 'import sys; sys.stdin.buffer.read()'
        with tempfile.TemporaryFile() as diagnostics, subprocess.Popen(
                [sys.executable, '-c', script], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                stderr=diagnostics) as child:
            with patch.object(source, 'read_response', side_effect=KeyboardInterrupt):
                with self.assertRaises(KeyboardInterrupt):
                    source.receipt(child, [('a.rs', b'')], diagnostics)
            self.assertIsNotNone(child.returncode)

    def test_t2730_file_read_bounds_bytes_and_keeps_text_line_endings(self):
        with tempfile.TemporaryDirectory() as name:
            root = Path(name)
            path = Path('line.rs')
            (root / path).write_bytes(b'fn line(){}\r\n')
            self.assertEqual(source.read_source(root, path), 'fn line(){}\n')
            with patch.object(source, 'UNIT_BYTES', 9), self.assertRaisesRegex(ValueError, 'line.rs'):
                source.read_source(root, path)

    def test_t2730_grouping_caps_count_and_total_utf8_bytes(self):
        with patch.object(source, 'UNIT_COUNT', 2), patch.object(source, 'REQUEST_BYTES', 5):
            units = [('a.rs', 'é'), ('b.rs', '🦀'), ('c.rs', ''), ('d.rs', '')]
            self.assertEqual([[p for p, _ in b] for b in source.batches(units)],
                             [['a.rs'], ['b.rs', 'c.rs'], ['d.rs']])
