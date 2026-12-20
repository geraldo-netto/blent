"""T2829: exercise production Make rules against small isolated helper inputs."""
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

from test_evdi_build import copy_accessory, copy_helper


class NativeIncrementalTest(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        copy_helper(self.root)
        copy_accessory(self.root)
        self.log = self.root / 'calls'
        self.cc = self.root / 'compiler'
        self.cc.write_text('#!/bin/sh\necho "$@" >> "$LOG"\nexec gcc "$@"\n')
        self.cc.chmod(0o700)
        self.output = self.root / "a'b $dollar" / "test binary"
        self.env = dict(os.environ, LOG=str(self.log))
        for helper in ('evdi', 'accessory'):
            directory = self.root / 'host' / helper
            for source in directory.glob('*.c'):
                source.write_text('/* stub */\n')
            (directory / 'local.h').write_text('#define VALUE 0\n')
            main = 'evdi_helper.c' if helper == 'evdi' else 'stream.c'
            (directory / main).write_text('#include "local.h"\nint main(void) {return VALUE;}\n')

    def build(self, *args, helper='evdi', check=True):
        self.log.write_text('')
        run = subprocess.run(['make', '-s', '-j3', f'CC={self.cc}', f'OUTPUT={self.output}', *args],
                             env=self.env, cwd=self.root / 'host' / helper, capture_output=True,
                             text=True, timeout=30)
        self.assertEqual(run.returncode == 0, check, run.stdout + run.stderr)
        return sum('-c' in line.split() for line in self.log.read_text().splitlines())

    def test_t2829_inputs_and_output(self):
        self.assertEqual(self.build(), 16)
        stamp = self.output.stat().st_mtime_ns
        self.assertEqual(self.build(), 0)
        self.assertEqual(self.output.stat().st_mtime_ns, stamp)
        path = self.root / 'host/evdi'
        (path / 'local.h').write_text('#define VALUE 1\n')
        self.assertEqual(self.build(), 1)
        self.assertEqual(subprocess.call([self.output]), 1)
        (path / 'device.c').write_text('int changed;\n')
        self.assertEqual(self.build(), 1)
        self.assertEqual(self.build('CFLAGS=-O1'), 16)
        self.cc.write_text(self.cc.read_text() + '# compiler changed\n')
        self.assertEqual(self.build('CFLAGS=-O1'), 16)
        self.output.write_text('stale')
        self.assertEqual(self.build('CFLAGS=-O1'), 0)
        self.assertEqual(subprocess.call([self.output]), 1)
        (path / '.native/device.o').write_text('truncated')
        self.assertEqual(self.build('CFLAGS=-O1'), 1)

    def test_t2829_failures_preserve_published_file(self):
        self.assertEqual(self.build(helper='accessory'), 5)
        previous = self.output.read_bytes()
        self.build('LIBUSB_LIBS=-lmissing_t2829', helper='accessory', check=False)
        self.assertEqual(previous, self.output.read_bytes())
        self.build('CFLAGS=-invalid_t2829', helper='accessory', check=False)
        self.assertEqual(previous, self.output.read_bytes())
        self.assertEqual(self.build(helper='accessory'), 0)

    def test_t2829_parallel_requests_share_no_partial_state(self):
        commands = [['make', '-s', '-j2', f'CC={self.cc}', f'OUTPUT={self.output}{index}',
                     f'CPPFLAGS=-DEXPECTED={index}'] for index in range(3)]
        directory = self.root / 'host/evdi'
        (directory / 'evdi_helper.c').write_text('int main(void) {return EXPECTED;}\n')
        builds = [subprocess.Popen(cmd, cwd=directory, env=self.env) for cmd in commands]
        for index, result in enumerate([task.wait(timeout=30) for task in builds]):
            self.assertEqual(result, 0)
            self.assertEqual(subprocess.call([f'{self.output}{index}']), index)

    def test_t2829_inspection_never_publishes_or_runs_compiler(self):
        for flag, succeeds in [('-n', True), ('-q', False), ('-t', True)]:
            with self.subTest(flag=flag):
                self.build(flag, check=succeeds)
                self.assertEqual(self.log.read_text(), '')
                self.assertFalse(self.output.exists())
                self.assertFalse((self.root / 'host/evdi/.native').exists())

    def test_t2829_replaced_link_input_reaches_binary_without_recompilation(self):
        directory = self.root / 'host/accessory'
        (directory / 'stream.c').write_text('int api(void); int main(void) {return api();}\n')
        for value, expected in [(1, 5), (2, 0)]:
            subprocess.run(['gcc', '-x', 'c', '-', '-c', '-o', 'api.o'], cwd=directory,
                           input=f'int api(void) {{return {value};}}', text=True, check=True)
            subprocess.run(['ar', 'rcs', 'libfixture.a', 'api.o'], cwd=directory, check=True)
            self.assertEqual(self.build('LIBUSB_LIBS=libfixture.a', helper='accessory'), expected)
            self.assertEqual(subprocess.call([self.output]), value)
