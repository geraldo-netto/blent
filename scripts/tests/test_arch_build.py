"""T497: Arch source builds preserve the target and replaceable-library contract."""
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import unittest

from test_evdi_build import copy_accessory, copy_helper, EMIT_OUTPUT

REPO = Path(__file__).resolve().parents[2]


def executable(path, body):
    path.write_text('#!/bin/bash\n' + body)
    path.chmod(0o700)


class ArchBuildTest(unittest.TestCase):
    def test_t1624_evdi_archive_matches_the_release_commit_pin(self):
        recipe = (REPO/'packaging/arch/PKGBUILD').read_text()
        release = (REPO/'scripts/build-release.sh').read_text()
        commit = re.search(r'^EVDI_COMMIT="([0-9a-f]{40})"$', release, re.M)[1]
        self.assertIn(f'_evdi={commit}', recipe)
        self.assertIn('https://codeload.github.com/DisplayLink/evdi/tar.gz/$_evdi', recipe)
        self.assertRegex(recipe, r"sha256sums=\('@BLENT_SOURCE_SHA256@' '[0-9a-f]{64}'\)")
        self.assertNotIn('evdi-${_evdi#v}', recipe)

    def test_t497_arch_build_uses_one_target_directory_and_replaceable_evdi_library(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            package = REPO/'packaging/arch/PKGBUILD'
            version = re.search(r'^pkgver=(.+)$', package.read_text(), re.M)[1]
            # T661: GitHub archives use the renamed repository as their root.
            source = root/('blent-' + version)
            copy_helper(source)
            copy_accessory(source)
            shutil.copy(REPO/'Makefile', source)
            builder = Path('packaging/appimage/rust_build.py')
            (source/builder.parent).mkdir(parents=True)
            shutil.copy(REPO/builder, source/builder)
            shutil.copy(REPO/'packaging/linux-payload.conf', source/'packaging')
            (root/'evdi-2713cd41932f2bd8697953a205862a68a966b5ba/library').mkdir(parents=True)
            bin = root/'bin'
            bin.mkdir()
            for name in ['cargo', 'make', 'gcc']:
                executable(bin/name, 'printf "%s|%s|%s\\n" "${0##*/}" "$PWD" "$*" >> "$T497_COMMANDS"\n')
            with (bin/'gcc').open('a') as gcc:
                gcc.write(EMIT_OUTPUT)
            with (bin/'make').open('a') as make:
                make.write('case " $* " in *" build "*|*" -C host/evdi "*) exec /usr/bin/make "$@";; esac\n')
            environment = dict(os.environ, PATH=str(bin) + os.pathsep + os.environ['PATH'], T497_COMMANDS=str(root/'commands'))
            result = subprocess.run(['bash', '-c', 'set -e; source "$1"; srcdir="$2"; build', 't497', str(package), str(root)],
                                    cwd=root, env=environment, capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stderr)
            commands = (root/'commands').read_text().splitlines()
            compiler = next(line for line in commands if 'capture_activity.o ' in line)
            usb = next(line for line in commands if 'accessory.o ' in line)
            self.assertIn(f'{source}/target/release/', usb)
            self.assertTrue((source/'target/release/blent-usb-io').is_file())
            self.assertIn('evdi-2713cd41932f2bd8697953a205862a68a966b5ba/library', commands[0])
            cargo = [line for line in commands if line.startswith('cargo|') and 'build --release' in line]
            self.assertEqual(len(cargo), 1)
            self.assertIn('--locked -p blent -p blent-gui -p blent-audio --features blent/accessory-transport', cargo[0])
            self.assertIn('-L' + str(root/'evdi-2713cd41932f2bd8697953a205862a68a966b5ba/library'), compiler)
            self.assertIn('-std=c11 -O3 -Wall -Wextra -Werror', next(line for line in commands if 'capture_activity.o.i' in line and ' -c ' in line))
            self.assertIn('-levdi -lpthread -Wl,-rpath,$ORIGIN', compiler)
            self.assertIn('frame_exchange.o .native/fifo_writer.o', compiler)
            self.assertIn('raw_ring.o', compiler, 'T418: shared capture must link in Arch packages')
            self.assertIn('capture_activity.o', compiler, 'T1021: link portable activity records')
            self.assertIn('capture_control.o', compiler, 'T1021: link native activity adapter')
            self.assertIn('idle_control.o', compiler, 'T1119: link shared idle validation')


if __name__ == '__main__':
    unittest.main()
