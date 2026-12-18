"""T1861. Pin generated edits to their exact source, diff and lane lifetime."""
import copy
import hashlib
from pathlib import Path
import sys
import tempfile
import threading
import unittest
from unittest.mock import patch

SCRIPTS = Path(__file__).resolve().parents[1]
sys.path[:0] = [str(SCRIPTS / 'mutation'), str(SCRIPTS)]
import generated
from generated_edits import edit, MARKER
from workspace import private_unchanged


class GeneratedEditsTest(unittest.TestCase):
    def setUp(self):
        owner = tempfile.TemporaryDirectory()
        self.addCleanup(owner.cleanup)
        self.root = Path(owner.name)
        self.source = self.root / 'source'
        self.source.mkdir()
        self.original = 'fn µ() { true }\n'
        (self.source / 'lib.rs').write_bytes(self.original.encode())
        self.hashes = {'lib.rs': hashlib.sha256(self.original.encode()).hexdigest()}
        self.changed = self.original.replace('true', 'false' + MARKER)
        self.row = dict(file='lib.rs', name='replace true', replacement='false',
                        span={'start': {'line': 1, 'column': 10}, 'end': {'line': 1, 'column': 14}},
                        diff='--- lib.rs\n+++ replace true\n@@ -1 +1 @@\n-' + self.original + '+' + self.changed)

    def test_exact_unicode_span_and_signed_diff(self):
        _, original, changed = edit(self.source, self.hashes, self.row)
        self.assertEqual((original, changed), (self.original.encode(), self.changed.encode()))

    def test_rejects_wrong_file_hash_coordinates_and_unrelated_edits(self):
        invalid = [dict(file='../lib.rs'), dict(replacement='true'), dict(diff=self.row['diff'].replace('@@ -1', '@@ -0')),
                   dict(diff=self.row['diff'].replace('-fn µ', '-fn x')), dict(diff=self.row['diff'] + '+extra\n')]
        for change in invalid:
            with self.subTest(change=change), self.assertRaises(ValueError):
                edit(self.source, self.hashes, dict(self.row, **change))
        for column in [0, 9, 18, 100]:
            row = copy.deepcopy(self.row)
            row['span']['end']['column'] = column
            with self.subTest(column=column), self.assertRaises(ValueError):
                edit(self.source, self.hashes, row)
        with self.assertRaises(ValueError):
            edit(self.source, {'lib.rs': 'wrong'}, self.row)

    def test_foreign_source_changes_stop_lane_before_second_candidate(self):
        def corrupt(source, *_args):
            (source / 'injected.rs').write_text('unexpected')
            return dict(outcome='caught', phases={})
        observed = []
        with patch.object(generated, 'phases', side_effect=corrupt):
            intact = generated.lane(self.root, self.source, self.hashes, [(0, self.row), (1, self.row)],
                                    {}, {}, 1, threading.Event(), lambda i, row: observed.append((i, row)))
        self.assertFalse(intact)
        self.assertEqual([(i, r['outcome']) for i, r in observed], [(0, 'tool_error')])
        self.assertTrue(private_unchanged(self.source, self.hashes))
        self.assertEqual((self.root / 'lane-0/lib.rs').read_text(), self.original)


TYPE_ERROR = """   Compiling producer v0.1.0 (/work/producer)
error[E0308]: mismatched types
 --> src/lib.rs:1:22
  |
1 | pub fn f() -> bool { 1 }
  |                      ^ expected `bool`, found integer

error: could not compile `producer` (lib test) due to 1 previous error
"""
LINKER_FAILURE = """   Compiling producer v0.1.0 (/work/producer)
error: linking with `cc` failed: exit status: 1
  |
  = note: collect2: fatal error: ld terminated with signal 9 [Killed]

error: could not compile `producer` (lib test) due to 1 previous error
"""
MISSING_LINKER = """error: linker `cc` not found
  |
  = note: No such file or directory (os error 2)

error: could not compile `producer` (lib test) due to 1 previous error
"""


class BuildClassificationTest(unittest.TestCase):
    """T1927: only located compiler diagnostics make a candidate unviable."""

    def classify(self, text, code=101):
        with tempfile.TemporaryDirectory() as directory:
            log = Path(directory) / 'build.log'
            log.write_text(text)
            return generated.build_result(code, log)

    def test_t1927_type_error_and_linker_failure_with_identical_exit_codes(self):
        self.assertEqual(self.classify(TYPE_ERROR), 'unviable')
        for failure in [LINKER_FAILURE, MISSING_LINKER, TYPE_ERROR + LINKER_FAILURE,
                        TYPE_ERROR.replace(' --> src/lib.rs:1:22\n', '')]:
            with self.subTest(failure=failure):
                self.assertEqual(self.classify(failure), 'tool_error',
                                 'T1927: environment failure credited as an unviable mutation')
        self.assertEqual(self.classify('', 0), 'built')
