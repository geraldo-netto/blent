"""T2940: exported compiler flags cannot remove the NV12 kernel vectorization."""
import os
from pathlib import Path
import platform
import re
import subprocess
import tempfile
import unittest

from test_evdi_build import copy_helper

# Baseline (SSE2) kernels. Each covers the unscaled loop and every scale.
KERNELS = {'convert_job', 'convert_adaptive_job', 'convert_rgba_job', 'convert_rgba_adaptive_job',
           'conv_copy_rgba_to_bgra'}
PACKED = re.compile(r'\tv?(pmull|pmadd|padd|psrl|packuswb|pand|por)\w* ')
# makepkg's x86-64 defaults, without its LTO option.
DISTRIBUTION = ('-march=x86-64 -mtune=generic -O2 -pipe -fno-plt -fexceptions -Wp,-D_FORTIFY_SOURCE=3 '
                '-Wformat -Werror=format-security -fstack-clash-protection -fcf-protection '
                '-fno-omit-frame-pointer -mno-omit-leaf-frame-pointer -g')


def packed_instructions(binary):
    listing = subprocess.run(['objdump', '-d', '--no-show-raw-insn', str(binary)], check=True,
                             capture_output=True, text=True).stdout
    counts, symbol = {}, None
    for line in listing.splitlines():
        if header := re.match(r'[0-9a-f]+ <(\w+)>:', line):
            symbol = header[1]
            counts.setdefault(symbol, 0)
        elif symbol and PACKED.search(line):
            counts[symbol] += 1
    return counts


@unittest.skipUnless(platform.machine() == 'x86_64', 'inspects x86-64 instructions')
class ConversionVectorizationTest(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory(prefix='blent-t2940-')
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        copy_helper(self.root)
        self.directory = self.root / 'host/evdi'
        self.log = self.root / 'calls'
        self.compiler = self.root / 'compiler'
        self.compiler.write_text('#!/bin/sh\necho "$@" >> "$LOG"\nexec gcc "$@"\n')
        self.compiler.chmod(0o700)

    def build(self, *arguments, exported=None):
        env = {key: value for key, value in os.environ.items() if key not in ('CFLAGS', 'CPPFLAGS')}
        if exported is not None:
            env['CFLAGS'] = exported
        self.log.write_text('')
        run = subprocess.run(['make', '-s', f'CC={self.compiler}', *arguments, '.native/conversion.o',
                              '.native/options.o'], cwd=self.directory, env=dict(env, LOG=str(self.log)),
                             capture_output=True, text=True, timeout=120)
        self.assertEqual(run.returncode, 0, run.stdout + run.stderr)
        calls = [line.split() for line in self.log.read_text().splitlines()]
        return {name: next((call for call in calls if '-c' in call and f'.native/{name}.o.i' in call), None)
                for name in ('conversion', 'options')}

    def assert_vectorized(self, binary):
        counts = packed_instructions(binary)
        self.assertLessEqual(KERNELS, set(counts), 'T2940: conversion kernel missing from the build')
        scalar = sorted(name for name in KERNELS if not counts[name])
        self.assertEqual(scalar, [], 'T2940: conversion kernels are not vectorized')

    def test_t2940_exported_flags_keep_vectorized_kernels(self):
        for flags in (None, '-O2', '-O2 -g', '-Os', '-O1', '-O0', '', '-O2 -fno-tree-vectorize', DISTRIBUTION):
            with self.subTest(exported=flags):
                self.build(exported=flags)
                self.assert_vectorized(self.directory / '.native/conversion.o')

    def test_t2940_command_line_flags_keep_vectorized_kernels(self):
        self.build('CFLAGS=-O2')
        self.assert_vectorized(self.directory / '.native/conversion.o')

    def test_t2940_distribution_flags_reach_every_object_unchanged(self):
        calls = self.build(exported=DISTRIBUTION)
        for name, call in calls.items():
            with self.subTest(object=name):
                start = call.index('-march=x86-64')
                self.assertEqual(call[start:start + len(DISTRIBUTION.split())], DISTRIBUTION.split())
        self.assertNotIn('-O3', calls['options'], 'T2940: only the kernels override the optimization level')
        unchanged = self.build(exported=DISTRIBUTION)
        self.assertEqual(unchanged, {'conversion': None, 'options': None})

    def test_t2940_link_time_optimization_keeps_vectorized_kernels(self):
        self.build(exported='-O2 -fPIC -flto=auto')
        library = self.root / 'conversion.so'
        subprocess.run(['gcc', '-O2', '-fPIC', '-flto=auto', '-shared', '-pthread',
                        str(self.directory / '.native/conversion.o'), '-o', str(library)],
                       check=True, capture_output=True, timeout=120)
        self.assert_vectorized(library)


if __name__ == '__main__':
    unittest.main()
