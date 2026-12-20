"""Offline release regressions; never contact a remote service."""
from pathlib import Path
import os
import re
import shutil
import subprocess
import tempfile
import unittest
import release_signing_fixture

REPO = Path(__file__).resolve().parents[2]


class ReleaseTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(prefix='blent-release-')
        self.addCleanup(self.tmp.cleanup)
        self.base = Path(self.tmp.name)
        self.root = self.base / 'project'
        self.root.mkdir()
        self.bin = self.base / 'bin'
        self.bin.mkdir()
        self.env = dict(os.environ, PATH=f'{self.bin}:{os.environ["PATH"]}',
                        GH_TOKEN='dummy-release-secret', RELEASE_DATE='2026-09-16',
                        BLENT_TEST_ROOT=str(self.base))
        self.write('Makefile', 'VERSION = 1.2.3\n')
        for file in ['host/Cargo.toml', 'host/audio/Cargo.toml', 'gui/Cargo.toml', 'common/Cargo.toml']:
            self.write(file, 'version = "1.2.3"\n')
        self.write('android/app/build.gradle.kts', 'versionCode = 12\nversionName = "1.2.3"\n')
        self.write('packaging/arch/PKGBUILD', 'pkgver=1.2.3\n')
        self.write('CHANGELOG.md', '## 1.2.3 — 2026-09-16\n')
        self.write('notes.md', 'Release notes\n')
        self.write('.gitignore', 'dist/\n')
        self.write('scripts/update-release-metadata.sh', '#!/bin/sh\nexit 0\n', True)
        for name in ['scripts/build-release.sh', 'packaging/build-packages.sh']:
            self.write(name, '#!/bin/sh\ntouch "$BLENT_TEST_ROOT/build-called"\nexit 42\n', True)
        self.write('scripts/publish-release.sh', (REPO / 'scripts/publish-release.sh').read_text(), True)
        for name in ['scripts/verify-release-apk.py', 'docs/release-certificate.pem', 'scripts/release-lock.sh']:
            self.write(name, (REPO / name).read_text())
        self.git('init', '-q')
        self.git('config', 'user.email', 'test@example.invalid')
        self.git('config', 'user.name', 'Regression Test')
        self.git('add', '.')
        self.git('commit', '-qm', 'release')
        self.git('tag', '-a', 'v1.2.3', '-m', 'release')
        subprocess.run(['git', 'init', '--bare', '-q', str(self.base / 'origin')], check=True)
        self.git('remote', 'add', 'origin', str(self.base / 'origin'))
        self.git('push', '-q', 'origin', 'HEAD:main', 'refs/tags/v1.2.3')

    def test_t2352_nested_builds_keep_the_lock_until_staging_finishes(self):
        helper = str(self.root / 'scripts/release-lock.sh')
        check = 'flock -nx . true && exit 42; bash "$1" true'
        outcome = subprocess.run(['bash', helper, 'bash', '-c', check, 'child', helper],
                                 cwd=self.root, env=self.env, capture_output=True)
        self.assertEqual(outcome.returncode, 0, outcome.stderr)
        subprocess.run(['flock', '-nx', '.', 'true'], cwd=self.root, check=True)

    def test_t2352_another_release_cannot_touch_shared_build_outputs(self):
        import fcntl
        (self.root / 'target-deb12').mkdir()
        stamp = self.root / 'target-deb12/.build-ok'
        stamp.write_text('original')
        script = self.root / 'scripts/build-release.sh'
        script.write_text((REPO / 'scripts/build-release.sh').read_text())
        self.write('packaging/linux-payload.conf', (REPO / 'packaging/linux-payload.conf').read_text())
        self.write('../bin/distrobox', '#!/bin/sh\nexit 42\n', True)
        directory = os.open(self.root, os.O_RDONLY)
        try:
            fcntl.flock(directory, fcntl.LOCK_EX)
            outcome = subprocess.run(['bash', script], cwd=self.root, env=self.env, capture_output=True)
            self.assertNotEqual(outcome.returncode, 0)
            self.assertTrue(stamp.exists(), 'active build marker was removed')
        finally:
            os.close(directory)
        outcome = subprocess.run(['bash', script], cwd=self.root, env=self.env, capture_output=True)
        self.assertEqual(outcome.returncode, 42)
        self.assertFalse(stamp.exists())

    def write(self, name, contents, executable=False):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(contents)
        if executable:
            path.chmod(0o755)
        return path

    def git(self, *args):
        return subprocess.run(['git', *args], cwd=self.root, check=True, capture_output=True, text=True).stdout.strip()

    def publish(self):
        return subprocess.run(['bash', 'scripts/publish-release.sh', 'notes.md'],
                              cwd=self.root, env=self.env, capture_output=True, text=True, timeout=10)

    def reject_before_build(self):
        result = self.publish()
        self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertFalse((self.base / 'build-called').exists(), result.stdout + result.stderr)

    def retag_fixture(self):
        self.git('add', '.')
        self.git('commit', '-qm', 'fixture inputs')
        self.git('tag', '-fa', 'v1.2.3', '-m', 'fixture release')
        self.git('push', '-q', '-f', 'origin', 'refs/tags/v1.2.3')

    def test_t262_metadata_requires_literal_versions_and_date(self):
        self.enable_uploads()
        self.write('scripts/build-release.sh', '#!/bin/sh\ntouch "$BLENT_TEST_ROOT/build-called"\nexit 42\n', True)
        cases = [(name, '1.2.3', '1x2x3') for name in
                 ['host/Cargo.toml', 'host/audio/Cargo.toml', 'gui/Cargo.toml', 'common/Cargo.toml',
                  'android/app/build.gradle.kts', 'packaging/arch/PKGBUILD', 'CHANGELOG.md']]
        cases += [('CHANGELOG.md', '2026-09-16', '2026-09-16-stale')]
        for name, before, after in cases:
            with self.subTest(file=name, value=after):
                path = self.root / name
                original = path.read_text()
                path.write_text(original.replace(before, after))
                self.retag_fixture()
                (self.base / 'build-called').unlink(missing_ok=True)
                try:
                    self.reject_before_build()
                    self.assertFalse((self.base / 'requests').exists(), 'T262: API reached')
                finally:
                    path.write_text(original)

    def test_t2292_origin_predecessor_missing_locally_still_blocks_reused_code(self):
        self.git('tag', 'v1.2.2')
        self.git('push', '-q', 'origin', 'refs/tags/v1.2.2')
        self.git('tag', '-d', 'v1.2.2')
        self.reject_before_build()

    def test_t1887_android_version_code_must_increase_over_previous_release(self):
        gradle = self.root / 'android/app/build.gradle.kts'
        current = gradle.read_text()
        for previous, accepted in [(11, True), (12, False), (13, False), ('12\nversionCode = 13', False)]:
            with self.subTest(previous=previous):
                subprocess.run(['git', 'tag', '-d', 'v1.2.2'], cwd=self.root, capture_output=True)
                self.git('checkout', '-q', '--detach')
                gradle.write_text(f'versionCode = {previous}\nversionName = "1.2.2"\n')
                self.git('commit', '-qam', 'previous release')
                self.git('tag', '-a', 'v1.2.2', '-m', 'previous release')
                self.git('push', '-q', '--force', 'origin', 'refs/tags/v1.2.2')
                self.git('checkout', '-q', 'v1.2.3')
                (self.base / 'build-called').unlink(missing_ok=True)
                result = self.publish()
                self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
                self.assertEqual((self.base / 'build-called').exists(), accepted,
                                 'T1887: version code check ' + result.stdout + result.stderr)
                self.assertEqual(gradle.read_text(), current)
        self.git('push', '-q', 'origin', ':refs/tags/v1.2.2')
        # Without an earlier release, the current code still has to be one decimal value.
        self.git('tag', '-d', 'v1.2.2')
        for invalid in ['', 'versionCode = 0x10\n', 'versionCode = 12\nversionCode = 13\n']:
            with self.subTest(invalid=invalid):
                gradle.write_text(invalid + 'versionName = "1.2.3"\n')
                self.retag_fixture()
                (self.base / 'build-called').unlink(missing_ok=True)
                self.reject_before_build()
                self.assertFalse((self.base / 'requests').exists(), 'T1887: API reached')

    def enable_uploads(self):
        for name in ['scripts/build-release.sh', 'packaging/build-packages.sh']:
            self.write(name, '#!/bin/sh\nexit 0\n', True)
        for name in ['blent-1.2.3-linux-x86_64.tar.gz', 'blent-1.2.3-x86_64.AppImage', 'blent-1.2.3-AppImage-sources.tar.gz',
                     'blent-1.2.3-PKGBUILD.tar.gz',
                     'blent-1.2.3/blent.apk']:
            self.write('dist/' + name, 'asset ' + name)
        self.git('add', '.')
        self.git('commit', '-qm', 'mock builds')
        self.git('tag', '-fa', 'v1.2.3', '-m', 'mock release')
        self.git('push', '-q', '-f', 'origin', 'refs/tags/v1.2.3')
        release_signing_fixture.install_tools(self.bin)
        # urllib is intercepted in every child interpreter. No real HTTP.
        site = self.base / 'sitecustomize.py'
        site.write_text((REPO / 'scripts/tests/release_api_stub.py').read_text())
        self.env['PYTHONPATH'] = str(self.base)
        real_python = shutil.which('python3')
        wrapper = self.bin / 'python3'
        wrapper.write_text(f'#!/bin/sh\nprintf "%s\\n" "$@" >> "$BLENT_TEST_ROOT/argv"\nexec {real_python} "$@"\n')
        wrapper.chmod(0o755)
        curl = self.bin / 'curl'
        curl.write_text("""#!/bin/sh\nprintf '%s\\n' "$@" >> "$BLENT_TEST_ROOT/argv"\nprintf '{"name":"asset","state":"uploaded"}\\n'\n""")
        curl.chmod(0o755)

    def test_t308_release_replaces_deb_with_appimage_and_dependency_sources(self):
        import json
        self.enable_uploads()
        for name in ['blent-1.2.3-x86_64.AppImage', 'blent-1.2.3-AppImage-sources.tar.gz']:
            self.write('dist/' + name, 'offline fixture')
        result = self.publish()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        assets = json.loads((self.base / 'api-state').read_text())['assets']
        names = {asset['name'] for asset in assets}
        self.assertIn('blent-1.2.3-x86_64.AppImage', names)
        self.assertIn('blent-1.2.3-AppImage-sources.tar.gz', names)
        self.assertFalse(any(name.endswith('.deb') for name in names))

    def test_t250_wrong_certificate_prevents_all_release_api_writes(self):
        self.enable_uploads()
        signer = self.bin / 'apksigner'
        signer.write_text('#!/bin/sh\necho "Signer #1 certificate SHA-256 digest: ' + '0' * 64 + '"\n')
        signer.chmod(0o755)
        result = self.publish()
        self.assertNotEqual(result.returncode, 0, 'T250: wrong-certificate APK was published')
        self.assertFalse((self.base / 'requests').exists(), 'T250: release API reached before signing verification')

    def test_t117_failed_uploads_never_publish(self):
        import json
        self.enable_uploads()
        for failure in ['http', 'api']:
            for index in range(6):
                with self.subTest(failure=failure, index=index):
                    (self.base / 'api-state').unlink(missing_ok=True)
                    self.env.update(BLENT_TEST_FAILURE=failure, BLENT_TEST_FAIL_INDEX=str(index))
                    result = self.publish()
                    self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
                    state = json.loads((self.base / 'api-state').read_text())
                    self.assertFalse(state['published'], 'incomplete release made public')
                    self.assertTrue(state['draft'])

    def test_t2031_unreadable_status_stops_each_release_gate(self):
        self.enable_uploads()
        self.write('scripts/build-release.sh', '#!/bin/sh\ntouch "$BLENT_TEST_ROOT/build-called"\n', True)
        self.retag_fixture()
        wrapper = self.bin / 'git'
        wrapper.write_text(f'''#!/bin/sh
if [ "$1" = status ] && [ -f "$BLENT_TEST_ROOT/$FAIL_WHEN" ]; then exit 77; fi
exec "{shutil.which('git')}" "$@"
''')
        wrapper.chmod(0o755)
        (self.base / 'before-build').touch()
        for marker in ('before-build', 'build-called'):
            with self.subTest(gate=marker):
                self.env['FAIL_WHEN'] = marker
                result = self.publish()
                self.assertNotEqual(result.returncode, 0)
                self.assertIn('cannot verify release source status', result.stderr)
                self.assertEqual((self.base / 'build-called').exists(), marker == 'build-called')
                self.assertFalse((self.base / 'requests').exists())

    def test_t263_source_changes_during_build_prevent_api_requests(self):
        self.enable_uploads()
        mutations = ['printf changed >> host/src/main.rs',
                     'printf changed >> host/src/main.rs\ngit add host/src/main.rs',
                     'printf injected > new-build-input.rs']
        for mutation in mutations:
            with self.subTest(mutation=mutation):
                for name in ['requests', 'api-state', 'argv']:
                    (self.base / name).unlink(missing_ok=True)
                self.write('host/src/main.rs', '// pristine tagged source\n')
                self.write('scripts/build-release.sh', '#!/bin/sh\nset -e\n' + mutation + '\n', True)
                self.retag_fixture()
                result = self.publish()
                self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
                self.assertFalse((self.base / 'requests').exists(), 'T263: source changed before API access')

    def test_t117_verifies_uploaded_set_and_digests(self):
        import json
        self.enable_uploads()
        for failure in ['digest', 'missing']:
            with self.subTest(failure=failure):
                (self.base / 'api-state').unlink(missing_ok=True)
                self.env['BLENT_TEST_FAILURE'] = failure
                result = self.publish()
                self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
                self.assertFalse(json.loads((self.base / 'api-state').read_text())['published'])

    def test_t117_only_complete_verified_release_is_published(self):
        import json
        self.enable_uploads()
        result = self.publish()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        state = json.loads((self.base / 'api-state').read_text())
        self.assertTrue(state['published'])
        self.assertEqual(len(state['assets']), 6)
        requests = [json.loads(line) for line in (self.base / 'requests').read_text().splitlines()]
        self.assertEqual(requests[-1]['method'], 'PATCH')
        self.assertTrue(any(r['method'] == 'GET' for r in requests))

    def test_t2291_rebuild_after_manifest_preserves_uploaded_checksum(self):
        import json
        self.enable_uploads()
        wrapper = self.bin / 'python3'
        wrapper.write_text(wrapper.read_text().replace('exec ',
            'if [ "$1" = - ]; then echo rebuilt > dist/blent-1.2.3-x86_64.AppImage; fi\nexec '))
        result = self.publish()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        state = json.loads((self.base / 'api-state').read_text())
        checksums = dict(line.split('  ', 1)[::-1] for line in
                         (self.root / 'dist/SHA256SUMS').read_text().splitlines())
        for asset in state['assets']:
            if asset['name'] in checksums:
                self.assertEqual(asset['digest'], 'sha256:' + checksums[asset['name']])

    def test_t2284_every_declared_asset_is_hashed_under_its_upload_name(self):
        import hashlib
        import json
        self.enable_uploads()
        self.write('dist/extra files/extra payload.txt', 'additional bytes')
        path = self.root / 'scripts/publish-release.sh'
        path.write_text(path.read_text().replace('ASSETS=(\n', 'ASSETS=(\n  "dist/extra files/extra payload.txt:text/plain"\n'))
        self.retag_fixture()
        result = self.publish()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        assets = json.loads((self.base / 'api-state').read_text())['assets']
        names = {asset['name'] for asset in assets} - {'SHA256SUMS'}
        pairs = [line.split('  ', 1) for line in (self.root / 'dist/SHA256SUMS').read_text().splitlines()]
        self.assertCountEqual([name for _, name in pairs], names)
        self.assertIn([hashlib.sha256(b'additional bytes').hexdigest(), 'extra payload.txt'], pairs)

    def test_t1912_apk_checksum_never_writes_its_published_name_in_dist(self):
        import hashlib
        self.enable_uploads()
        apk = (self.root / 'dist/blent-1.2.3/blent.apk').read_bytes()
        for failure in [None, 'http']:
            with self.subTest(failure=failure):
                sibling = self.write('dist/blent.apk', 'preexisting sibling')
                (self.base / 'api-state').unlink(missing_ok=True)
                self.env.pop('BLENT_TEST_FAILURE', None)
                if failure:
                    self.env.update(BLENT_TEST_FAILURE=failure, BLENT_TEST_FAIL_INDEX='0')
                result = self.publish()
                self.assertEqual(result.returncode != 0, failure is not None, result.stdout + result.stderr)
                self.assertEqual(sibling.read_text(), 'preexisting sibling',
                                 'T1912: checksum generation replaced an unrelated dist artifact')
                sums = (self.root / 'dist/SHA256SUMS').read_text().splitlines()
                self.assertEqual(sums[-1], hashlib.sha256(apk).hexdigest() + '  blent.apk')
                self.assertEqual(len(sums), 5)

    def test_t118_credentials_absent_from_arguments_and_logs(self):
        self.enable_uploads()
        result = self.publish()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        arguments = (self.base / 'argv').read_text()
        self.assertNotIn(self.env['GH_TOKEN'], arguments + result.stdout + result.stderr)
        requests = (self.base / 'requests').read_text().splitlines()
        import json
        self.assertGreaterEqual(len(requests), 7)
        self.assertTrue(all(json.loads(line)['authorized'] for line in requests))

    def test_t225_t661_publisher_routes_every_request_to_fork(self):
        import json
        from urllib.parse import urlsplit
        self.enable_uploads()
        result = self.publish()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        requests = (self.base / 'requests').read_text().splitlines()
        self.assertGreaterEqual(len(requests), 9)
        for line in requests:
            url = urlsplit(json.loads(line)['url'])
            self.assertIn(url.netloc, ['api.github.com', 'uploads.github.com'])
            self.assertTrue(url.path.startswith('/repos/geraldo-netto/blent/releases'), url.geturl())
        self.assertIn('https://github.com/geraldo-netto/blent/releases/tag/v1.2.3', result.stdout)

    def test_t225_t661_active_project_links_target_fork(self):
        # T393: Rust consumers share the endpoint through common::release.
        files = [
            'README.md', 'CHANGELOG.md', 'CITATION.cff', 'host/src/update.rs',
            'common/src/release.rs',
            'gui/src/main.rs', 'gui/src/project_links.rs',
            'scripts/blent.service', 'scripts/publish-release.sh',
            'packaging/arch/PKGBUILD',
            'android/app/src/main/java/com/blent/UpdateCheck.kt',
            'android/app/src/main/java/com/blent/MainActivity.kt',
        ]
        files.extend(str(path.relative_to(REPO)) for path in (REPO / 'docs').iterdir() if path.is_file())
        # T585: keep authorship notices without original repository hyperlinks.
        for name in files:
            with self.subTest(file=name):
                text = (REPO / name).read_text()
                self.assertNotIn('github.com/majmichu1/', text)
                self.assertNotIn('majmichu1.github.io/', text)
        for name in ['common/src/release.rs',
                     'android/app/src/main/java/com/blent/UpdateCheck.kt']:
            self.assertIn('https://api.github.com/repos/geraldo-netto/blent/releases/latest',
                          (REPO / name).read_text())
        self.assertIn('https://github.com/geraldo-netto/blent/archive/refs/tags/v$pkgver.tar.gz',
                      (REPO / 'packaging/arch/PKGBUILD').read_text())

    def test_t100_newer_head_rejected(self):
        self.write('new-source', 'new')
        self.git('add', '.')
        self.git('commit', '-qm', 'newer')
        self.reject_before_build()

    def test_t100_divergent_remote_tag_rejected(self):
        self.git('tag', '-fa', 'v1.2.3', '-m', 'different annotation')
        self.reject_before_build()

    def test_t100_missing_remote_tag_rejected(self):
        self.git('push', '-q', 'origin', ':refs/tags/v1.2.3')
        self.reject_before_build()

    def test_t100_matching_annotated_refs_reach_build(self):
        result = self.publish()
        self.assertEqual(result.returncode, 42, result.stdout + result.stderr)
        self.assertTrue((self.base / 'build-called').exists())


class MetadataTest(unittest.TestCase):
    FILES = ['docs/index.html', 'docs/llms.txt', 'docs/sitemap.xml', 'CITATION.cff']

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(prefix='blent-metadata-')
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        for name in self.FILES + ['scripts/update-release-metadata.sh']:
            target = self.root / name
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(REPO / name, target)

    def update(self, check=False):
        return subprocess.run(
            ['bash', 'scripts/update-release-metadata.sh'] + (['--check'] if check else [])
            + ['9.9.9', '2030-01-02'], cwd=self.root, capture_output=True, text=True, timeout=10)

    def test_t277_invalid_input_preserves_all_metadata(self):
        citation = self.root / 'CITATION.cff'
        citation.write_text(citation.read_text().replace('version:', 'missing-version-marker:'))
        original = {name: (self.root / name).read_bytes() for name in self.FILES}
        for missing_file in [False, True]:
            with self.subTest(missing_file=missing_file):
                for name, contents in original.items():
                    (self.root / name).write_bytes(contents)
                if missing_file:
                    citation.unlink()
                before = {name: (self.root / name).read_bytes() for name in self.FILES
                          if (self.root / name).exists()}
                result = self.update()
                self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
                for name, contents in before.items():
                    self.assertEqual((self.root / name).read_bytes(), contents,
                                     'T277: failed validation modified ' + name)

    def test_t277_check_is_read_only_and_valid_update_completes(self):
        before = {name: (self.root / name).read_bytes() for name in self.FILES}
        self.assertNotEqual(self.update(check=True).returncode, 0)
        for name, contents in before.items():
            self.assertEqual((self.root / name).read_bytes(), contents)
        result = self.update()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn('version: "9.9.9"', (self.root / 'CITATION.cff').read_text())
        self.assertIn('Download 9.9.9</a>', (self.root / 'docs/index.html').read_text())
        self.assertIn('<lastmod>2030-01-02</lastmod>', (self.root / 'docs/sitemap.xml').read_text())
        result = self.update(check=True)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_t350_prepare_release_from_unpublished_fork(self):
        """An unpublished checkout must not need fake publication metadata."""
        (self.root / 'docs/index.html').write_text('''
"softwareVersion": "1.2.3",
"datePublished": null,
"dateModified": "2026-09-17",
"downloadUrl": null,
<a id="release-download" class="btn primary" href="development.md">Build from source</a>
<p id="release-status">No published fork release.</p>
<span id="source-version">1.2.3</span>
<time datetime="2026-09-17">2026-09-17</time>
blent-1.2.3-x86_64.AppImage
blent-1.2.3-PKGBUILD.tar.gz
blent-1.2.3-linux-x86_64.tar.gz
''')
        (self.root / 'docs/llms.txt').write_text(
            'Current version: 1.2.3 (unreleased). Metadata updated: 2026-09-17.\n'
            'Release status: unpublished fork; build from source.\n')
        (self.root / 'CITATION.cff').write_text(
            'version: "1.2.3"\n# date-released: unpublished\n')
        before = {name: (self.root / name).read_bytes() for name in self.FILES}
        self.assertNotEqual(self.update(check=True).returncode, 0)
        for name, contents in before.items():
            self.assertEqual((self.root / name).read_bytes(), contents)
        result = self.update()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        page = (self.root / 'docs/index.html').read_text()
        self.assertIn('Download 9.9.9</a>', page)
        self.assertIn('releases/tag/v9.9.9', page)
        self.assertIn('Release candidate 9.9.9', page)
        self.assertIn('"datePublished": null', page)
        self.assertIn('"downloadUrl": null', page)
        citation = (self.root / 'CITATION.cff').read_text()
        self.assertNotRegex(citation, r'(?m)^date-released:')
        self.assertIn('# date-released: unpublished', citation)
        facts = (self.root / 'docs/llms.txt').read_text()
        self.assertIn('Current version: 9.9.9 (unreleased)', facts)
        self.assertIn('Release status: candidate 9.9.9', facts)
        prepared = {name: (self.root / name).read_bytes() for name in self.FILES}
        result = self.update(check=True)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        for name, contents in prepared.items():
            self.assertEqual((self.root / name).read_bytes(), contents)


if __name__ == '__main__':
    unittest.main()
