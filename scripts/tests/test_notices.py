"""T129: shipped documentation and license links resolve in each artifact."""
from contextlib import ExitStack
from pathlib import Path
import os
import re
import shutil
import subprocess
import tempfile
import unittest
from unittest.mock import patch
from urllib.parse import unquote, urlsplit
import release_signing_fixture

REPO = Path(__file__).resolve().parents[2]
NOTICES = ['LICENSE', 'COPYRIGHT.md', 'THIRD_PARTY_LICENSES.md', 'licenses/libevdi-LGPL-2.1.txt']
DOC_BUILD_INPUTS = ('scripts/copy-distribution-docs.sh', 'packaging/distribution-docs.txt')
LOCAL_EXTRAS = ('docs/settings.md~', 'licenses/local-notice-not-for-release.txt')


def omitted_fixture_inputs(directory, names):
    relative = Path(directory).relative_to(REPO)
    if relative == Path('docs'):
        return {'reviews', 'benchmarks'}.intersection(names)
    if relative == Path('scripts/rust-source'):
        return {'target', '__pycache__'}.intersection(names)
    return {'__pycache__'}.intersection(names)


class NoticeTest(unittest.TestCase):
    def test_t129_tar_appimage_and_arch_include_notices(self):
        with tempfile.TemporaryDirectory(prefix='blent-notices-') as tmp, ExitStack() as contexts:
            root = Path(tmp)
            version = self.copy_sources(root)
            # T2083: packaging must use the exact source copy even if the checkout changes.
            contexts.enter_context(patch(__name__ + '.REPO', root / 'unavailable-checkout'))
            def write(name, body, executable=False):
                path = root / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(body)
                if executable:
                    path.chmod(0o755)
            for name in LOCAL_EXTRAS:
                write(name, 'local working copy')
            for name in ['release/blent', 'release/blent-gui', 'release/blent-audio', 'release/blent-usb-broker', 'release/blent-usb-io', 'evdi_helper', 'evdi-src/library/libevdi.so.1.15.0']:
                write('target-deb12/' + name, '#!/bin/sh\nexit 0\n', True)
            write('bin/distrobox', '#!/bin/bash\nif [ "$BLENT_TEST_BUILD" = portable ]; then touch target-deb12/.build-ok; else shift 3; shift 2; bash -c "$@"; fi\n', True)
            write('bin/objdump', '#!/bin/sh\necho GLIBC_2.36\n', True)
            write('bin/readelf', '#!/bin/sh\ncat << EOF\n(RUNPATH) Library runpath: [\\$ORIGIN]\n(NEEDED) Shared library: [libevdi.so.1]\nEOF\n', True)
            write('android/gradlew', '#!/bin/sh\nexit 0\n', True)
            write('android/app/build/outputs/apk/release/app-release.apk', 'apk')
            release_signing_fixture.install_tools(root / 'bin')
            env = dict(os.environ, PATH=f'{root}/bin:{os.environ["PATH"]}', BLENT_TEST_BUILD='portable')
            def run(*args):
                result = subprocess.run(args, cwd=root, env=env, capture_output=True, text=True)
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                return result.stdout
            run('bash', 'scripts/build-release.sh')
            extracted = root / 'unpacked'
            extracted.mkdir()
            run('tar', '-xf', f'dist/blent-{version}-linux-x86_64.tar.gz', '-C', str(extracted))
            docs = extracted / f'blent-{version}'
            self.verify_docs(docs)
            present = [name for name in DOC_BUILD_INPUTS if os.path.lexists(docs / name)]
            self.assertEqual(present, [], 'T2057: build inputs shipped in portable tarball')
            self.assertEqual((docs / 'scripts/setup-evdi.sh').read_bytes(), (root / 'scripts/setup-evdi.sh').read_bytes(), 'T269: portable setup missing')
            self.assertEqual((docs / 'scripts/gpu-boot-order.sh').read_bytes(),
                             (root / 'scripts/gpu-boot-order.sh').read_bytes(), 'T700: portable GPU ordering missing')
            env['BLENT_TEST_BUILD'] = 'packages'
            import appimage_fixture
            import arch_source_fixture
            appimage_fixture.install(root)
            arch_source_fixture.install(root)
            run('bash', 'packaging/build-packages.sh')
            self.verify_docs(root / 'dist/appimage-docs-fixture')
            self.assertEqual((root / 'dist/appimage-docs-fixture/scripts/setup-evdi.sh').read_bytes(),
                             (root / 'scripts/setup-evdi.sh').read_bytes(), 'T269: AppImage setup missing')
            source = root / f'blent-{version}'
            shutil.copytree(docs, source)
            # Arch CI overlays the source tree on the extracted portable binaries.
            for name in DOC_BUILD_INPUTS:
                shutil.copy2(root / name, source / name)
            (source / 'target/release').mkdir(parents=True)
            (source / 'host/evdi').mkdir(parents=True)
            for name in ['blent', 'blent-gui', 'blent-audio', 'blent-usb-broker', 'blent-usb-io']:
                shutil.copy(docs / 'bin' / name, source / 'target/release' / name)
            shutil.copy(docs / 'bin/evdi_helper', source / 'host/evdi/evdi_helper')
            (root / 'evdi-2713cd41932f2bd8697953a205862a68a966b5ba/library').mkdir(parents=True)
            shutil.copy(docs / 'bin/libevdi.so.1.15.0', root / 'evdi-2713cd41932f2bd8697953a205862a68a966b5ba/library/')
            run('bash', '-c', 'set -e; source "$PWD/packaging/arch/PKGBUILD"; srcdir="$PWD"; pkgdir="$PWD/arch"; package')
            self.verify_docs(root / 'arch/usr/share/doc/blent')
            self.assertEqual((root / 'arch/usr/share/blent/setup-evdi.sh').read_bytes(), (root / 'scripts/setup-evdi.sh').read_bytes(), 'T269: Arch setup missing')
            self.assertEqual((root / 'arch/usr/share/blent/gpu-boot-order.sh').read_bytes(),
                             (root / 'scripts/gpu-boot-order.sh').read_bytes(), 'T700: Arch GPU ordering missing')

    def test_t2081_fixture_does_not_copy_local_evidence(self):
        with tempfile.TemporaryDirectory() as directory:
            source, staged = Path(directory) / 'source', Path(directory) / 'staged'
            staged.mkdir()
            for name in ['docs/reviews/raw', 'docs/benchmarks/raw', 'docs/benchmarks.md',
                         'docs/assets/guide.svg', 'scripts/benchmarks/current.py',
                         'scripts/rust-source/target/debug/tool', 'scripts/tests/__pycache__/test.pyc']:
                path = source / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text('fixture')
            (source / 'Makefile').write_text('VERSION = fixture\n')
            with patch(__name__ + '.REPO', source):
                self.copy_sources(staged)
            self.assertEqual(sorted(p.relative_to(staged).as_posix() for p in staged.rglob('*') if p.is_file()),
                             ['Makefile', 'docs/assets/guide.svg', 'docs/benchmarks.md', 'scripts/benchmarks/current.py'])

    def copy_sources(self, root):
        for name in ['Makefile', 'README.md', 'LICENSE', 'COPYRIGHT.md', 'THIRD_PARTY_LICENSES.md', 'SECURITY.md',
                     'CHANGELOG.md', 'CONTRIBUTING.md', 'scripts', 'packaging', 'docs', 'licenses']:
            source = REPO / name
            if not source.exists():
                continue
            if source.is_dir():
                shutil.copytree(source, root / name, ignore=omitted_fixture_inputs)
            else:
                shutil.copy(source, root / name)

        # T302: expectations follow the copied source version, not this release.
        return re.search(r'^VERSION = (\S+)$', (root / 'Makefile').read_text(), re.M)[1]

    def verify_docs(self, folder):
        extras = [name for name in LOCAL_EXTRAS if os.path.lexists(folder / name)]
        self.assertEqual(extras, [], 'T2395: local files were staged for distribution')
        for name in NOTICES:
            self.assertTrue((folder / name).is_file(), f'missing {folder / name}')
        # T2020: resolve local links from each shipped document's own directory.
        for document in sorted(folder.rglob('*.md')):
            for link in re.findall(r'\]\(([^)\s]+)\)', document.read_text()):
                url = urlsplit(link)
                if url.scheme or url.netloc or not url.path:
                    continue
                target = (document.parent / unquote(url.path)).resolve()
                self.assertTrue(target.is_relative_to(folder.resolve()) and target.exists(),
                                f'{document.relative_to(folder)}: broken packaged link {link}')


if __name__ == '__main__':
    unittest.main()
