"""T2033: exercise the dynamic loader when switching installation routes."""
from pathlib import Path
import subprocess
import tempfile
import unittest

from shell_fixture import run
from test_installer import PROGRAMS, REPO, SOURCE


def library(directory, version):
    name = 'libevdi.so.1.15.0'
    subprocess.run(['cc', '-shared', '-fPIC', '-Wl,-soname,libevdi.so.1',
                    '-x', 'c', '-', '-o', directory / name],
                   input=f'int version(void) {{ return {version}; }}', text=True, check=True)
    (directory / 'libevdi.so.1').symlink_to(name)


def helper(directory, system):
    subprocess.run(['cc', '-x', 'c', '-', '-L', system, '-l:libevdi.so.1',
                    f'-Wl,-rpath,$ORIGIN:{system}', '-o', directory / 'evdi_helper'],
                   input='int version(void); int main(void) { return version(); }',
                   text=True, check=True)


class EvdiTransitionTest(unittest.TestCase):
    def install(self, project, dest, stub=''):
        return run(SOURCE + '\nPROJECT_DIR=$1\nBIN_DIR=$2\nstage_notices() { :; }\n' + stub + '\ninstall_binaries',
                   [project, dest], cwd=REPO, capture_output=True, text=True)

    def test_t2033_source_switch_and_rollback_select_the_intended_library(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            bundle, source = root / 'bundle/bin', root / 'source/target/release'
            dest, system = root / 'installed', root / 'system'
            for directory in (bundle, source, dest, system):
                directory.mkdir(parents=True)
            library(system, 42)
            library(bundle, 17)
            for directory in (bundle, source):
                for name in PROGRAMS:
                    (directory / name).touch()
                helper(directory, system)
            native_helper = root / 'source/host/evdi/evdi_helper'
            native_helper.parent.mkdir(parents=True)
            (source / 'evdi_helper').rename(native_helper)
            installed = self.install(bundle.parent, dest)
            self.assertEqual(installed.returncode, 0, installed.stderr)
            old_inode = (dest / 'libevdi.so.1').stat().st_ino
            unrelated = dest / 'libevdi.so.1.user-copy'
            unrelated.write_text('keep')
            self.assertEqual(subprocess.run([dest / 'evdi_helper']).returncode, 17)
            stub = 'mv() { if [[ $* == *"/next/blent-gui "* ]]; then return 7; fi; command mv "$@"; }'
            failed = self.install(source.parents[1], dest, stub)
            self.assertNotEqual(failed.returncode, 0)
            self.assertEqual((dest / 'libevdi.so.1').stat().st_ino, old_inode)
            self.assertEqual(subprocess.run([dest / 'evdi_helper']).returncode, 17)
            changed = self.install(source.parents[1], dest)
            self.assertEqual(changed.returncode, 0, changed.stderr)
            self.assertEqual(subprocess.run([dest / 'evdi_helper']).returncode, 42)
            self.assertFalse((dest / 'libevdi.so.1').is_symlink())
            self.assertFalse((dest / 'libevdi.so.1.15.0').exists())
            self.assertEqual(unrelated.read_text(), 'keep')
