"""T220: Make must share its jobserver with Cargo and respect dry runs."""
from pathlib import Path
import os
import shutil
import subprocess
import tempfile
import unittest

from test_evdi_build import compiler_spy, copy_accessory, copy_helper

REPO = Path(__file__).resolve().parents[2]
CARGO = '''#!/usr/bin/env python3
import os, re, stat
match = re.search(r'--jobserver-auth=([^ ]+)', os.environ['MAKEFLAGS'])
assert match, 'T220: parallel Make omitted jobserver authentication'
auth = match.group(1)
if auth.startswith('fifo:'):
    assert stat.S_ISFIFO(os.stat(auth[5:]).st_mode)
else:
    for descriptor in auth.split(','):
        os.fstat(int(descriptor))
print('T220: cargo executed with usable jobserver', *os.sys.argv[1:])
'''


class MakeTest(unittest.TestCase):
    def native_make_fixtures(self, root):
        (root/'scripts').mkdir(exist_ok=True)
        shutil.copy(REPO/'scripts/release-lock.sh', root/'scripts')
        copy_helper(root)
        copy_accessory(root)
        builder = Path('packaging/appimage/rust_build.py')
        (root/builder.parent).mkdir(parents=True, exist_ok=True)
        shutil.copy(REPO/builder, root/builder)
        shutil.copy(REPO/'packaging/linux-payload.conf', root/'packaging')

    def make_environment(self, tools=None):
        env = dict(os.environ)
        for name in ['MAKEFLAGS', 'MFLAGS', 'CARGO_MAKEFLAGS']:
            env.pop(name, None)
        if tools is not None:
            env['PATH'] = str(tools) + os.pathsep + env['PATH']
        return env

    def run_dist(self, portable, *flags, container=None, listed='blent-build'):
        with tempfile.TemporaryDirectory(prefix='blent-make-dist-') as tmp:
            root = Path(tmp)
            self.native_make_fixtures(root)
            makefile = (REPO / 'Makefile').read_text()
            for directory in ['scripts', 'packaging', 'bin']:
                (root / directory).mkdir(exist_ok=True)
            for path in ['scripts/build-release.sh', 'packaging/build-packages.sh']:
                script = root / path
                script.write_text('#!/bin/sh\nprintf "executed\\n" >> release-marker\n')
                script.chmod(0o755)
            distrobox = root / 'bin/distrobox'
            distrobox.write_text('#!/bin/sh\nprintf " %s \\n" "$BLENT_TEST_CONTAINER_LIST"\n')
            distrobox.chmod(0o755)
            # Replace only the local fixture target; production dist dispatch stays intact.
            prefix = makefile[:makefile.index('dist-local-build: build')]
            (root / 'Makefile').write_text(prefix + 'dist-local-build: build\n\t@:\n')
            cargo = root / 'cargo'
            cargo.write_text(CARGO)
            cargo.chmod(0o755)
            env = self.make_environment(root / 'bin')
            env.pop('BLENT_BUILD_CONTAINER', None)
            env['BLENT_TEST_CONTAINER_LIST'] = listed if portable else ''
            if container is not None:
                env['BLENT_BUILD_CONTAINER'] = container
            result = subprocess.run(
                ['make', '-j2', *flags, 'dist', f'CARGO={cargo}', f'CC={compiler_spy(root)}'],
                cwd=root, env=env, capture_output=True, text=True)
            marker = root / 'release-marker'
            return result, marker.read_text() if marker.exists() else ''

    def test_t2248_make_builds_all_locked_release_packages_once(self):
        result = self.run_build()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(result.stdout.count('T220: cargo executed with usable jobserver'), 1)
        self.assertIn('--locked -p blent -p blent-gui -p blent-audio --features blent/accessory-transport', result.stdout)
        self.assertEqual(result.stdout.count('--locked'), 1)

    def test_t304_dist_uses_the_requested_build_container(self):
        for requested, listed, portable in [
            ('custom-build', 'custom-build', True),
            ('custom-build', 'blent-build', False),
            ('ci.build', 'ci.build', True),
            ('ci.build', 'ciXbuild', False),
            ('ci-build', 'ci-build-backup', False),
            ('', 'blent-build', True),
            (None, 'blent-build', True),
        ]:
            with self.subTest(requested=requested, listed=listed):
                result, marker = self.run_dist(True, container=requested, listed=listed)
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                self.assertEqual(marker, 'executed\nexecuted\n' if portable else '')
                if not portable:
                    self.assertIn(f'no {requested} container', result.stdout)
                    self.assertIn('T220: cargo executed with usable jobserver', result.stdout)

    def test_t291_dist_inspection_never_executes_release_scripts(self):
        for flag, expected_status in [('-n', 0), ('-t', 0), ('-q', 1)]:
            for portable in [False, True]:
                with self.subTest(flag=flag, portable=portable):
                    result, marker = self.run_dist(portable, flag)
                    self.assertEqual(result.returncode, expected_status, result.stdout + result.stderr)
                    self.assertEqual(marker, '', 'T291: Make inspection executed a release build')
                    self.assertNotIn('T220: cargo executed', result.stdout)

    def test_t291_dist_still_dispatches_portable_and_parallel_local_builds(self):
        result, marker = self.run_dist(True)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(marker, 'executed\nexecuted\n')
        result, marker = self.run_dist(False)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(marker, '')
        self.assertIn('T220: cargo executed with usable jobserver', result.stdout)

    def run_build(self, *flags):
        with tempfile.TemporaryDirectory(prefix='blent-make-') as tmp:
            root = Path(tmp)
            self.native_make_fixtures(root)
            (root / 'Makefile').write_text((REPO / 'Makefile').read_text())
            cargo = root / 'cargo'
            cargo.write_text(CARGO)
            cargo.chmod(0o755)
            return subprocess.run(['make', '-j2', *flags, 'build', f'CARGO={cargo}', f'CC={compiler_spy(root)}'],
                                  cwd=root, env=self.make_environment(), capture_output=True, text=True)

    def test_t261_failed_make_install_preserves_existing_binaries(self):
        with tempfile.TemporaryDirectory(prefix='blent-make-install-') as tmp:
            root = Path(tmp)
            self.native_make_fixtures(root)
            (root / 'Makefile').write_text((REPO / 'Makefile').read_text())
            (root / 'scripts').mkdir(exist_ok=True)
            for name in ['scripts/install.sh', 'scripts/user-registration.sh']:
                shutil.copy(REPO / name, root / name)
            source = root / 'target/release'
            source.mkdir(parents=True)
            installed = root / 'installed bin'
            installed.mkdir()
            for name in ['blent', 'blent-gui', 'evdi_helper']:
                (installed / name).write_text('old-' + name)
            (source / 'blent').write_text('new daemon')
            # Missing GUI/helper simulates a damaged build artifact after build.
            result = subprocess.run(['make', '-o', 'build', 'install', f'BIN_DIR={installed}'],
                                    cwd=root, capture_output=True, text=True)
            self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
            for name in ['blent', 'blent-gui', 'evdi_helper']:
                self.assertEqual((installed / name).read_text(), 'old-' + name,
                                 'T261: failed make install removed working binaries')
            self.assertEqual(list(installed.glob('.blent-*')), [])

    def test_t1911_legacy_adb_target_cannot_touch_owned_routes(self):
        with tempfile.TemporaryDirectory(prefix='blent-make-adb-') as tmp:
            root = Path(tmp)
            adb = root / 'mock-adb'
            adb.write_text('#!/bin/sh\nprintf "%s\\n" "$*" >> commands\nexit 1\n')
            adb.chmod(0o755)
            result = subprocess.run(['make', '-f', str(REPO / 'Makefile'), 'adb', 'ADB=./mock-adb'],
                                    cwd=root, env=self.make_environment(), capture_output=True, text=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertFalse((root / 'commands').exists())
            self.assertIn("No rule to make target 'adb'", result.stderr)

    def test_t619_android_install_grants_runtime_permissions_without_starting_camera(self):
        with tempfile.TemporaryDirectory(prefix='blent-android-install-') as tmp:
            root = Path(tmp)
            self.native_make_fixtures(root)
            (root / 'Makefile').write_text((REPO / 'Makefile').read_text())
            adb = root / 'adb'
            adb.write_text('#!/bin/sh\nprintf "%s\\n" "$@" > adb-arguments\n')
            adb.chmod(0o755)
            result = subprocess.run(['make', '-o', 'android', 'android-install', 'ADB=./adb'],
                                    cwd=root, env=self.make_environment(), capture_output=True, text=True, timeout=5)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertEqual((root / 'adb-arguments').read_text().splitlines(),
                             ['install', '-r', '-g', 'android/app/build/outputs/apk/debug/app-debug.apk'],
                             'T619: install must grant declared runtime permissions, with no launch/broadcast')

    def test_t1213_explicit_usb_build_uses_selected_compiler_and_refreshes_output(self):
        compiler = r'''#!/bin/sh
previous=
for argument do
    if [ "$previous" = -o ]; then
        printf 'fresh selected compiler\n' > "$argument"
        exit 0
    fi
    previous=$argument
done
exit 43
'''
        for explicit, stale in [(False, False), (False, True), (True, True)]:
            with self.subTest(explicit=explicit, stale=stale), tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp); self.native_make_fixtures(root)
                (root/'Makefile').write_text((REPO/'Makefile').read_text())
                (root/'tools').mkdir()
                for name, text in [('gcc', compiler), ('cc', '#!/bin/sh\nexit 42\n')]:
                    path=root/'tools'/name; path.write_text(text); path.chmod(0o755)
                output=root/'target/release/blent-usb-io'; output.parent.mkdir(parents=True)
                if stale: output.write_text('stale output newer than source')
                args=['make','build-usb-helper']
                if explicit: args.append('CC='+str(root/'tools/gcc'))
                result=subprocess.run(args,cwd=root,env=self.make_environment(root/'tools'),capture_output=True,text=True)
                self.assertEqual(result.returncode,0,result.stdout+result.stderr)
                self.assertEqual(output.read_text(),'fresh selected compiler\n')

    def test_t220_parallel_build_passes_open_jobserver(self):
        result = self.run_build()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn('T220: cargo executed with usable jobserver', result.stdout)

    def test_t220_dry_run_does_not_execute_cargo(self):
        for flag, expected_status in [('-n', 0), ('-t', 0), ('-q', 1)]:
            with self.subTest(flag=flag):
                result = self.run_build(flag)
                self.assertEqual(result.returncode, expected_status, result.stdout + result.stderr)
                self.assertNotIn('T220: cargo executed', result.stdout)


if __name__ == '__main__':
    unittest.main()
