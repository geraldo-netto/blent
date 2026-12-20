"""T101: failed container/package builds cannot reuse older output."""
from pathlib import Path
import os
import shutil
import subprocess
import tempfile
import unittest
from unittest.mock import patch

from test_evdi_build import copy_accessory, copy_helper

REPO = Path(__file__).resolve().parents[2]


class PackageTest(unittest.TestCase):
    def test_t428_portable_build_rejects_unverified_evdi_cache(self):
        from test_notices import NoticeTest
        for mode in ['wrong', 'dirty', 'probe-error', 'missing', 'valid']:
            with self.subTest(mode=mode), tempfile.TemporaryDirectory(prefix='blent-evdi-cache-') as tmp:
                root = Path(tmp)
                NoticeTest().copy_sources(root)
                self.portable_fixture(root)
                git = root / 'bin/git'
                git.write_text('''#!/bin/bash
if [ "$1" = clone ]; then
    mkdir -p target-deb12/evdi-src/library
    printf fixture > target-deb12/evdi-src/library/libevdi.so.1.15.0
    touch clone-called
    exit 0
fi
case " $* " in
    *" rev-parse HEAD "*)
        if [ "$BLENT_TEST_CACHE" = wrong ]; then echo wrong; else echo "$BLENT_TEST_REVISION"; fi ;;
    *" status "*)
        [ "$BLENT_TEST_CACHE" != probe-error ] || exit 42
        [ "$BLENT_TEST_CACHE" != dirty ] || echo ' M library/evdi_lib.c' ;;
    *) exit 1 ;;
esac
exit 0
''')
                git.chmod(0o755)
                if mode == 'missing':
                    shutil.rmtree(root / 'target-deb12/evdi-src')
                build = (REPO / 'scripts/build-release.sh').read_text()
                import re
                revision = re.search(r'^EVDI_COMMIT="([0-9a-f]+)"$', build, re.M)
                env = dict(os.environ, PATH=f'{root}/bin:{os.environ["PATH"]}', HOME=str(root / 'home'),
                           BLENT_TEST_CACHE=mode, BLENT_TEST_REVISION=revision[1] if revision else 'expected')
                result = subprocess.run(['bash', 'scripts/build-release.sh'], cwd=root, env=env,
                                        capture_output=True, text=True, timeout=20)
                if mode in ['wrong', 'dirty', 'probe-error']:
                    self.assertNotEqual(result.returncode, 0, 'T428: unverified cache was accepted')
                    self.assertIn('EVDI source', result.stdout + result.stderr)
                    self.assertFalse((root / 'target-deb12/.build-ok').exists())
                else:
                    self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                    self.assertEqual((root / 'clone-called').exists(), mode == 'missing')

    def test_t101_container_and_appimage_failures_reject_stale_assets(self):
        for mode in ['container', 'appimage', 'noop', 'success']:
            with self.subTest(mode=mode), tempfile.TemporaryDirectory(prefix='blent-packages-') as tmp:
                root = Path(tmp)
                assets = self.create_fixture(root)
                env = dict(os.environ, PATH=f'{root}/bin:{os.environ["PATH"]}', BLENT_TEST_MODE=mode)
                result = subprocess.run(['bash', 'packaging/build-packages.sh'], cwd=root, env=env, capture_output=True, text=True)
                if mode == 'success':
                    self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                    self.assertTrue(all((root / 'dist' / name).is_file() for name in assets))
                else:
                    self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
                    self.assertFalse((root / 'dist' / assets[-1]).exists())
                    for name in assets[:-1]:
                        path = root / 'dist' / name
                        self.assertEqual(path.read_text(), 'stale', 'T2432 prior package was lost')
                    self.assertFalse((root / 'dist/.packages-ok').exists())

    def test_t1624_generated_arch_sources_have_real_checksums(self):
        import hashlib
        import tarfile
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            self.create_fixture(root)
            env = dict(os.environ, PATH=f'{root}/bin:{os.environ["PATH"]}', BLENT_TEST_MODE='success')
            result = subprocess.run(['bash', 'packaging/build-packages.sh'], cwd=root,
                                    env=env, capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            with tarfile.open(root/'dist/blent-1.2.3-PKGBUILD.tar.gz') as archive:
                recipe = archive.extractfile('PKGBUILD').read().decode()
            self.assertNotIn('SKIP', recipe, 'T1624: release source integrity must be checked')
            self.assertIn(hashlib.sha256(b'T1624 release archive bytes').hexdigest(), recipe)
            self.assertNotIn('@BLENT_SOURCE_SHA256@', recipe)
            self.verify_arch_digest(root, recipe)

    def verify_arch_digest(self, root, recipe):
        (root/'PKGBUILD').write_text(recipe)
        for content, accepted in [(b'T1624 release archive bytes', True), (b'altered archive', False)]:
            (root/'source.tar.gz').write_bytes(content)
            result = subprocess.run(['bash', '-c',
                'source PKGBUILD; printf "%s  source.tar.gz\\n" "${sha256sums[0]}" | sha256sum --check'],
                cwd=root, capture_output=True, text=True)
            self.assertEqual(result.returncode == 0, accepted, result.stdout + result.stderr)

    def test_t1624_download_failure_cannot_publish_arch_recipe(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            self.create_fixture(root)
            scratch = root/'scratch'
            scratch.mkdir()
            env = dict(os.environ, PATH=f'{root}/bin:{os.environ["PATH"]}',
                       TMPDIR=str(scratch), BLENT_TEST_MODE='archive-failure')
            result = subprocess.run(['bash', 'packaging/build-packages.sh'], cwd=root,
                                    env=env, capture_output=True, text=True)
            self.assertNotEqual(result.returncode, 0, 'T1624: unverified source download accepted')
            self.assertFalse((root/'dist/blent-1.2.3-PKGBUILD.tar.gz').exists())
            self.assertEqual(list(scratch.iterdir()), [], 'T1624: failed source download retained scratch')

    def test_t1973_arch_source_budget_funds_current_archive_and_remains_bounded(self):
        with tempfile.TemporaryDirectory(prefix='blent-arch-budget-') as tmp:
            root = Path(tmp)
            self.create_fixture(root)
            env = dict(os.environ, PATH=f'{root}/bin:{os.environ["PATH"]}', BLENT_TEST_MODE='large-archive')
            result = subprocess.run(['bash', 'packaging/build-packages.sh'], cwd=root, env=env,
                                    capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertTrue((root/'dist/blent-1.2.3-PKGBUILD.tar.gz').is_file())

    def test_t1217_supported_outputs_need_only_current_package_tools(self):
        with tempfile.TemporaryDirectory(prefix='blent-supported-packages-') as tmp:
            root = Path(tmp)
            assets = self.create_fixture(root)
            env = dict(os.environ, PATH=f'{root}/bin:{os.environ["PATH"]}', BLENT_TEST_MODE='success')
            result = subprocess.run(['bash', 'packaging/build-packages.sh'], cwd=root,
                                    env=env, capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            for name in assets:
                self.assertNotEqual((root/'dist'/name).read_bytes(), b'stale')
            self.assertEqual(len(assets), 3)

    def test_t235_checkout_paths_are_literal_container_arguments(self):
        for name in ["project with spaces", "project'quote", 'project$(touch INJECTED)`touch INJECTED`']:
            with self.subTest(name=name), tempfile.TemporaryDirectory(prefix='blent-quoting-') as tmp:
                root = Path(tmp) / name
                root.mkdir()
                self.create_fixture(root)
                # Execute the actual inner program and preserve its positional arguments.
                stub = root / 'bin/distrobox'
                stub.write_text('#!/bin/bash\nshift 3\n[ "$1" = bash ] && shift\n[ "$1" = -lc ] && shift\nexec bash -c "$@"\n')
                env = dict(os.environ, PATH=f'{root}/bin:{os.environ["PATH"]}', BLENT_TEST_MODE='success')
                result = subprocess.run(['bash', 'packaging/build-packages.sh'], cwd=root,
                                        env=env, capture_output=True, text=True, timeout=20)
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                self.assertFalse((root / 'INJECTED').exists())

    def test_t235_portable_build_uses_literal_checkout_path(self):
        from test_notices import NoticeTest
        for name in ["project with spaces", "project'quote", 'project$(touch INJECTED)`touch INJECTED`']:
            with self.subTest(name=name), tempfile.TemporaryDirectory(prefix='blent-build-path-') as tmp:
                root = Path(tmp) / name
                root.mkdir()
                version = NoticeTest().copy_sources(root)
                self.portable_fixture(root)
                env = dict(os.environ, PATH=f'{root}/bin:{os.environ["PATH"]}', HOME=str(root / 'home'))
                result = subprocess.run(['bash', 'scripts/build-release.sh'], cwd=root,
                                        env=env, capture_output=True, text=True, timeout=20)
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                self.assertTrue((root / f'dist/blent-{version}-linux-x86_64.tar.gz').is_file())
                self.assertFalse((root / 'INJECTED').exists())
                arguments = (root / 'native-helper-arguments').read_text()
                self.assertIn('capture_activity.c', arguments, 'T1021: release links wire contract')
                self.assertIn('capture_control.c', arguments, 'T1021: release links native control')
                self.assertIn('idle_control.c', arguments, 'T1119: release links shared idle validation')

    def test_t236_release_rejects_new_glibc_in_bundled_evdi(self):
        from test_notices import NoticeTest
        with tempfile.TemporaryDirectory(prefix='blent-abi-') as tmp:
            root = Path(tmp)
            version = NoticeTest().copy_sources(root)
            self.portable_fixture(root)
            (root / 'bin/objdump').write_text('#!/bin/sh\ncase "$2" in *libevdi*) echo GLIBC_2.37;; *) echo GLIBC_2.36;; esac\n')
            env = dict(os.environ, PATH=f'{root}/bin:{os.environ["PATH"]}', HOME=str(root / 'home'))
            result = subprocess.run(['bash', 'scripts/build-release.sh'], cwd=root,
                                    env=env, capture_output=True, text=True)
            self.assertNotEqual(result.returncode, 0, 'T236: shipped library exceeds the documented ABI floor')
            self.assertFalse((root / f'dist/blent-{version}-linux-x86_64.tar.gz').exists())

    def portable_fixture(self, root):
        copy_helper(root)
        copy_accessory(root)
        import release_signing_fixture
        release_signing_fixture.install_tools(root / "bin")
        files = {
            'bin/distrobox': '#!/bin/bash\nshift 3; shift 2; exec bash -c "$@"\n',
            'bin/git': '#!/bin/sh\ncase " $* " in *" rev-parse HEAD "*) echo 2713cd41932f2bd8697953a205862a68a966b5ba;; *" status "*) exit 0;; *) exit 1;; esac\n',
            'bin/objdump': '#!/bin/sh\necho GLIBC_2.36\n',
            'bin/readelf': '#!/bin/sh\ncat << EOF\n(RUNPATH) Library runpath: [\\$ORIGIN]\n(NEEDED) Shared library: [libevdi.so.1]\nEOF\n',
            'android/gradlew': '#!/bin/sh\nexit 0\n',
            'android/app/build/outputs/apk/release/app-release.apk': 'apk',
        }
        for name in ['cargo', 'make', 'gcc']:
            files['bin/' + name] = '#!/bin/sh\nexit 0\n'
        files['bin/make'] = '#!/bin/sh\ncase " $* " in *" build "*|*" -C host/evdi "*) exec /usr/bin/make "$@";; esac\n'
        from test_evdi_build import EMIT_OUTPUT
        files['bin/gcc'] = '#!/bin/sh\nprintf "%s\\n" "$*" >> "$PWD/../../native-helper-arguments"\n' + EMIT_OUTPUT
        for name in ['release/blent', 'release/blent-gui', 'release/blent-audio', 'release/blent-usb-broker', 'release/blent-usb-io', 'evdi_helper', 'evdi-src/library/libevdi.so.1.15.0']:
            files['target-deb12/' + name] = '#!/bin/sh\nexit 0\n'
        for name, text in files.items():
            path = root / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(text)
            path.chmod(0o755)

    def test_t235_make_preserves_release_notes_path(self):
        with tempfile.TemporaryDirectory(prefix='blent-notes-path-') as tmp:
            root = Path(tmp)
            shutil.copy(REPO / 'Makefile', root)
            (root / 'scripts').mkdir()
            publisher = root / 'scripts/publish-release.sh'
            publisher.write_text('#!/bin/sh\nprintf "%s\n" "$#" "$@" > arguments\n')
            publisher.chmod(0o755)
            notes = "notes with 'quotes' $(touch INJECTED) `touch INJECTED`.md"
            result = subprocess.run(['make', 'publish', 'NOTES=' + notes], cwd=root,
                                    capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertEqual((root / 'arguments').read_text().splitlines(), ['1', notes])
            self.assertFalse((root / 'INJECTED').exists())

    def test_t2085_package_fixture_uses_only_distribution_docs(self):
        from test_notices import NoticeTest
        with tempfile.TemporaryDirectory() as directory:
            source = Path(directory) / 'source'
            staged = Path(directory) / 'fixture'
            source.mkdir()
            NoticeTest().copy_sources(source)
            for name in ['reviews', 'benchmarks']:
                raw = source / 'docs' / name / 'raw.log'
                raw.parent.mkdir()
                raw.write_text('local evidence')
            with patch(__name__ + '.REPO', source):
                self.create_fixture(staged)
            self.assertEqual((staged / 'docs/benchmarks.md').read_bytes(),
                             (source / 'docs/benchmarks.md').read_bytes())
            self.assertFalse((staged / 'docs/reviews').exists())
            self.assertFalse((staged / 'docs/benchmarks').exists())

    def create_fixture(self, root):
        def write(name, body, executable=False):
            path = root / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(body)
            if executable:
                path.chmod(0o755)
        for name in ['packaging/build-packages.sh', 'scripts/release-lock.sh',
                     'packaging/arch/PKGBUILD', 'packaging/arch/blent.install']:
            write(name, (REPO / name).read_text(), name.endswith('.sh'))
        subprocess.run(['bash', REPO / 'scripts/copy-distribution-docs.sh', root], check=True)
        write('scripts/copy-distribution-docs.sh', (REPO / 'scripts/copy-distribution-docs.sh').read_text(), True)
        write('packaging/linux-payload.conf', (REPO / 'packaging/linux-payload.conf').read_text())
        write('packaging/distribution-docs.txt', (REPO / 'packaging/distribution-docs.txt').read_text())
        write('Makefile', 'VERSION = 1.2.3\n')
        for name in ['blent', 'blent-gui', 'blent-audio', 'evdi_helper', 'libevdi.so.1.15.0']:
            write('dist/blent-1.2.3/bin/' + name, 'binary', True)
        for name in ['scripts/setup-evdi.sh', 'scripts/blent.desktop', 'packaging/icons/blent.svg', 'packaging/icons/blent-pen.svg',
                     'packaging/blent-evdi.conf', 'packaging/blent-modules.conf',
                     'packaging/60-blent-uinput.rules']:
            write(name, 'fixture')
        assets = ['blent-1.2.3-x86_64.AppImage', 'blent-1.2.3-AppImage-sources.tar.gz', 'blent-1.2.3-PKGBUILD.tar.gz']
        for name in assets + ['blent-1.2.3-linux-x86_64.tar.gz', '.packages-ok']:
            write('dist/' + name, 'stale')
        write('bin/distrobox', '#!/bin/bash\nif [ "$BLENT_TEST_MODE" != container ]; then shift 3; shift 2; bash -c "$@"; fi\nexit 0\n', True)
        import appimage_fixture
        import arch_source_fixture
        appimage_fixture.install(root)
        arch_source_fixture.install(root)
        return assets


if __name__ == '__main__':
    unittest.main()
