"""T336: native source workflows must build and consume the same artifact directory."""
from pathlib import Path
import json
import os
import re
import shutil
import subprocess
import tarfile
import tempfile
import unittest

import test_notices

REPO = Path(__file__).resolve().parents[2]


def write(root, name, body, executable=False):
    path = root / name
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(body)
    if executable:
        path.chmod(0o755)
    return path


def fixture(root, selection, stale):
    version = test_notices.NoticeTest().copy_sources(root)
    import test_make
    test_make.MakeTest().native_make_fixtures(root)
    # The fake Cargo producer emits scripts without a Rust dependency graph.
    write(root, 'packaging/appimage/rust_graph.py', 'def release_packages(repo, run, *, audio): return []\n')
    tools = root / 'tools'
    tools.mkdir()
    import release_signing_fixture
    release_signing_fixture.install_tools(tools)
    shutil.copy(REPO / 'testdata/cargo_output.py', tools / 'cargo')
    (tools / 'cargo').chmod(0o755)
    write(root, 'tools/gcc', r'''#!/bin/sh
output=
previous=
for argument do
    if [ "$previous" = -o ]; then output=$argument; break; fi
    previous=$argument
done
mkdir -p "$(dirname "$output")"
case "$output" in
    *blent-usb-io) printf '#!/bin/sh\nprintf "fresh-blent-usb-io %%s\\n" "${1:-}"\n' > "$output" ;;
    *) printf '#!/bin/sh\necho fresh-helper\n' > "$output" ;;
esac
chmod +x "$output"
''', True)
    for tool in ['sudo', 'systemctl', 'gtk-update-icon-cache', 'kbuildsycoca6']:
        write(root, 'tools/' + tool, '#!/bin/sh\nexit 0\n', True)
    write(root, 'android/gradlew', '#!/bin/sh\nexit 0\n', True)
    write(root, 'android/app/build/outputs/apk/release/app-release.apk', 'fixture-apk')
    write(root, 'fixture.so', 'fixture-library')
    if stale:
        for name in ['blent', 'blent-gui', 'blent-audio', 'blent-usb-broker', 'blent-usb-io']:
            write(root, 'target/release/' + name, '#!/bin/sh\necho stale\n', True)
    env = dict(os.environ, HOME=str(root / 'home'), PATH=str(tools) + os.pathsep + os.environ['PATH'],
               BLENT_T336_CARGO_LOG=str(root / 'cargo.log'))
    for key in ['CARGO_TARGET_DIR', 'CARGO_BUILD_TARGET_DIR', 'MAKEFLAGS', 'MFLAGS', 'CARGO_MAKEFLAGS',
                'XDG_CONFIG_HOME', 'XDG_DATA_HOME', 'XDG_CACHE_HOME']:
        env.pop(key, None)
    selected = "cache's space;$(touch injected)"
    if selection == 'absolute':
        env['CARGO_TARGET_DIR'] = str(root / selected)
    elif selection == 'relative':
        env['CARGO_TARGET_DIR'] = selected
    else:
        write(root, '.cargo/config.toml', '[build]\ntarget-dir = ' + json.dumps(selected) + '\n')
    return env, version


class BuildOutputTest(unittest.TestCase):
    def test_t1210_cargo_fixture_emits_current_broker_without_claiming_native_helper(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            env, _ = fixture(root, 'relative', False)
            self.run_command(root, env, str(root/'tools/cargo'), 'build', '--target-dir', str(root/'target'))
            self.assertTrue((root/'target/release/blent-usb-broker').is_file())
            self.assertFalse((root/'target/release/blent-usb-io').exists())

    def test_t757_run_uses_safe_capacity_setup_and_stops_on_failure(self):
        for status in [0, 1]:
            with self.subTest(status=status), tempfile.TemporaryDirectory() as temp:
                root = Path(temp)
                env, _ = fixture(root, 'relative', False)
                write(root, 'tools/sudo', '#!/bin/sh\nprintf "%s\\n" "$*" >> "' + str(root / 'sudo.log') + '"\ncase "$*" in *setup-evdi.sh*) exit ' + str(status) + ';; esac\n', True)
                result = subprocess.run(['make', 'run'], cwd=root, env=env, capture_output=True, text=True)
                calls = (root / 'sudo.log').read_text()
                self.assertIn('sh scripts/setup-evdi.sh', calls.splitlines(), 'T757: run bypassed safe setup')
                self.assertNotIn('modprobe -q evdi', calls)
                self.assertEqual(result.returncode == 0, status == 0)
                self.assertEqual('fresh-blent start' in result.stdout, status == 0)

    def test_t640_linux_ci_checks_private_namespaces_before_collection(self):
        workflow = (REPO / '.github/workflows/build.yml').read_text()
        preflight = 'unshare --user --map-root-user --mount --pid --fork true'
        self.assertIn(preflight, workflow, 'T640: CI must prove private namespace support')
        self.assertLess(workflow.index(preflight), workflow.index('cargo llvm-cov'))
        self.assertIn('sudo apparmor_parser -r testdata/ci-unshare.apparmor', workflow)
        profile = (REPO / 'testdata/ci-unshare.apparmor').read_text()
        self.assertIn('profile unshare /usr/bin/unshare flags=(unconfined)', profile)
        self.assertIn('userns,', profile)

    def test_t639_android_ci_avoids_retired_sdk_tools(self):
        workflow = (REPO / '.github/workflows/build.yml').read_text()
        steps = re.split(r'(?m)^      - ', workflow)
        setup = [step for step in steps if 'uses: android-actions/setup-android@' in step]
        self.assertTrue(setup, 'T639: Android SDK setup must remain in the build')
        for step in setup:
            packages = re.search(r'(?m)^          packages: [\"\']?([^\"\'\n]+)', step)
            self.assertIsNotNone(packages, 'T639: default SDK packages include retired tools')
            selected = packages.group(1).split()
            self.assertNotIn('tools', selected, 'T639: SDK tools package no longer exists')
            self.assertIn('platform-tools', selected, 'T639: retain supported SDK platform tools')

    def run_command(self, root, env, *command):
        result = subprocess.run(command, cwd=root, env=env, capture_output=True, text=True)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertFalse((root / 'injected').exists(), 'T336: target path evaluated as shell code')
        return result.stdout

    def test_t2834_explicit_audio_install_requires_helper(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            env, _ = fixture(root, 'relative', False)
            self.run_command(root, env, 'make', 'install-audio')
            installed = root / 'home/.local/bin'
            helper = installed / 'blent-audio'
            self.assertEqual(self.run_command(root, env, str(helper), 'probe'), 'fresh-blent-audio probe\n')
            (root/'target/release/blent-audio').unlink()
            result = subprocess.run(['bash', 'scripts/install.sh', '--with-audio', '--user-install', str(installed)],
                                    cwd=root, env=env, capture_output=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn(b'blent-audio', result.stderr)
            self.assertTrue(helper.exists())

    def verify_installed(self, root, env, installed):
        self.assertFalse((installed / 'blent-audio').exists())
        for name in ['blent', 'blent-gui', 'blent-usb-broker', 'blent-usb-io']:
            output = self.run_command(root, env, str(installed / name), 'probe')
            self.assertEqual(output, f'fresh-{name} probe\n', 'T336: stale artifact installed')
        self.assertEqual(self.run_command(root, env, str(installed / 'evdi_helper')), 'fresh-helper\n')
        inventory = installed.parent / 'share/doc/blent/bundled/manifest.json'
        self.assertIn('blent-gui', json.loads(inventory.read_text())['files'])

    def test_t2835_default_upgrade_retires_only_managed_audio(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            env, _ = fixture(root, 'relative', True)
            self.run_command(root, env, 'make', 'install-audio')
            installed = root / 'home/.local/bin'
            helper = installed / 'blent-audio'
            manifest = installed.parent / 'share/doc/blent/bundled/manifest.json'
            original = manifest.read_bytes()
            self.assertIn('blent-audio', json.loads(original)['files'])
            source = (root / 'scripts/install.sh').read_text().removesuffix('main "$@"\n')
            fail = 'mv() { if [[ $* == *"/next/blent-gui "* ]]; then return 7; fi; command mv "$@"; }'
            write(root, 'scripts/fail.sh', source + fail + '\nmain "$@"\n')
            failed = subprocess.run(['bash', 'scripts/fail.sh', '--user-install', str(installed)],
                                    cwd=root, env=env, capture_output=True)
            self.assertEqual(failed.returncode, 7, failed.stderr)
            self.assertTrue(helper.is_file())
            self.assertEqual(manifest.read_bytes(), original)
            self.run_command(root, env, 'make', 'install')
            self.assertTrue((root/'target/release/blent-audio').exists())
            self.verify_installed(root, env, installed)
            self.assertNotIn('blent-audio', json.loads(manifest.read_text())['files'])

    def test_t2835_default_install_preserves_unmanaged_audio(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            env, _ = fixture(root, 'relative', True)
            self.run_command(root, env, 'make', 'install-audio')
            helper = root / 'home/.local/bin/blent-audio'
            helper.write_text('custom')
            for symlink in [False, True]:
                if symlink:
                    helper.unlink()
                    helper.symlink_to('absent')
                result = subprocess.run(['make', 'install'], cwd=root, env=env, capture_output=True)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(b'unmanaged', result.stdout + result.stderr)
                self.assertEqual(helper.readlink() if symlink else helper.read_text(),
                                 Path('absent') if symlink else 'custom')

    def test_t2802_source_install_preserves_unmanaged_notices_and_binaries(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            env, _ = fixture(root, 'relative', True)
            env['BLENT_RELEASE_TARGET'] = str(root / 'target')
            write(root, 'host/evdi/evdi_helper', 'helper', True)
            write(root, 'prefix/bin/blent', 'original', True)
            write(root, 'prefix/share/doc/blent/bundled/custom', 'unmanaged')
            installed = root / 'prefix/bin'
            failed = subprocess.run(['bash', 'scripts/install.sh', '--user-install', str(installed)],
                                    cwd=root, env=env, capture_output=True, text=True)
            self.assertNotEqual(failed.returncode, 0)
            self.assertIn('Refusing to overwrite unmanaged notices', failed.stdout + failed.stderr)
            self.assertEqual(list(installed.iterdir()), [installed / 'blent'])
            self.assertEqual((installed / 'blent').read_text(), 'original')
            self.assertEqual((root / 'prefix/share/doc/blent/bundled/custom').read_text(), 'unmanaged')

    def test_t2771_prefix_reinstall_replaces_notices_and_failed_publication_restores_them(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            env, _ = fixture(root, 'relative', True)
            installed = root / 'custom prefix/bin'
            env['BLENT_RELEASE_TARGET'] = str(root / 'target')
            write(root, 'host/evdi/evdi_helper', 'helper', True)
            command = ['bash', 'scripts/install.sh', '--user-install', str(installed)]
            self.run_command(root, env, *command)
            notices = installed.parent / 'share/doc/blent/bundled'
            manifest = notices / 'manifest.json'
            original = manifest.read_bytes()
            (notices / 'obsolete').touch()
            write(root, 'target/release/blent-gui', 'new gui', True)
            source = (root / 'scripts/install.sh').read_text().removesuffix('main "$@"\n')
            fail = 'mv() { if [[ $* == *"/next/blent-gui "* ]]; then return 7; fi; command mv "$@"; }'
            write(root, 'scripts/fail.sh', source + fail + '\nmain "$@"\n')
            failed = subprocess.run(['bash', 'scripts/fail.sh', *command[2:]], cwd=root, env=env, capture_output=True)
            self.assertNotEqual(failed.returncode, 0)
            self.assertEqual(original, manifest.read_bytes())
            self.run_command(root, env, *command)
            self.assertNotEqual(original, manifest.read_bytes())
            self.assertFalse((notices / 'obsolete').exists())

    def test_t336_source_installer_builds_the_artifacts_it_installs(self):
        for selection in ['absolute', 'relative', 'config']:
            for stale in [False, True]:
                with self.subTest(selection=selection, stale=stale), tempfile.TemporaryDirectory() as temp:
                    root = Path(temp) / "source's space;$(touch injected)"
                    root.mkdir()
                    env, _ = fixture(root, selection, stale)
                    source = (root / 'scripts/install.sh').read_text().removesuffix('main "$@"\n')
                    write(root, 'scripts/source-fixture.sh', source + '\nbuild_if_needed\nBIN_DIR="$HOME/installed"\nmkdir -p "$BIN_DIR"\ninstall_binaries\n')
                    self.run_command(root, env, 'bash', 'scripts/source-fixture.sh')
                    self.verify_installed(root, env, root / 'home/installed')
                    built = json.loads((root / 'cargo.log').read_text().splitlines()[-1])[0]
                    self.assertEqual(Path(built), root / 'target')

    def test_t2353_explicit_target_override_reaches_every_consumer(self):
        for option in ['BLENT_RELEASE_TARGET', 'CARGO_TARGET_DIR']:
            with self.subTest(option=option), tempfile.TemporaryDirectory() as temp:
                root = Path(temp)
                env, version = fixture(root, 'relative', True)
                write(root, 'host/evdi/evdi_helper', 'obsolete helper')
                selected = f'{option}=chosen $dollar output'
                helper = 'EVDI_OUTPUT=chosen $dollar helper'
                self.run_command(root, env, 'make', 'install', selected, helper)
                self.verify_installed(root, env, root / 'home/.local/bin')
                self.assertTrue((root / 'chosen $dollar output/release/blent').is_file())
                self.assertTrue((root / 'host/evdi/chosen $dollar helper').is_file())
                for target, argument in [('run', 'start'), ('list', 'list-displays'), ('status', 'status'), ('stop', 'stop')]:
                    output = self.run_command(root, env, 'make', target, selected, helper)
                    self.assertIn(f'fresh-blent {argument}', output)
                self.run_command(root, env, 'make', 'dist-local', selected, helper, 'LIBEVDI=fixture.so')
                with tarfile.open(root / f'dist/blent-{version}-linux-x86_64.tar.gz') as archive:
                    for name, marker in [('evdi_helper', b'fresh-helper'), ('blent', b'fresh-blent')]:
                        self.assertIn(marker, archive.extractfile(f'blent-{version}/bin/{name}').read())

    def test_t336_make_build_install_run_and_dist_share_outputs(self):
        for selection in ['absolute', 'relative', 'config']:
            with self.subTest(selection=selection), tempfile.TemporaryDirectory() as temp:
                root = Path(temp)
                env, version = fixture(root, selection, True)
                self.run_command(root, env, 'make', 'install')
                self.verify_installed(root, env, root / 'home/.local/bin')
                for target, argument in [('run', 'start'), ('status', 'status'), ('stop', 'stop'), ('list', 'list-displays')]:
                    output = self.run_command(root, env, 'make', target)
                    self.assertIn(f'fresh-blent {argument}\n', output, 'T336: stale Make action')
                self.run_command(root, env, 'make', 'dist-local', 'LIBEVDI=fixture.so')
                with tarfile.open(root / f'dist/blent-{version}-linux-x86_64.tar.gz') as archive:
                    self.assertFalse(any(n.endswith('/bin/blent-audio') for n in archive.getnames()))
                    for name in ['blent', 'blent-gui', 'blent-usb-broker', 'blent-usb-io']:
                        binary = archive.extractfile(f'blent-{version}/bin/{name}').read()
                        self.assertIn(f'fresh-{name}'.encode(), binary, 'T336: stale distribution')
                self.run_command(root, env, 'make', 'clean')
                self.assertFalse((root / 'target').exists(), 'T336: clean targeted a different directory')

    def test_t2397_failed_staging_apk_and_archiving_keep_the_prior_release(self):
        for path in ('local', 'portable'):
            with self.subTest(path=path), tempfile.TemporaryDirectory() as temp:
                root = Path(temp)
                env, version, command = self.archive_fixture(root, path)
                archive = root / f'dist/blent-{version}-linux-x86_64.tar.gz'
                self.run_command(root, env, *command)
                original = archive.read_bytes()
                with tarfile.open(archive) as current:
                    old_apk = current.extractfile(f'blent-{version}/blent.apk').read()
                write(root, 'android/app/build/outputs/apk/release/app-release.apk', 'retry-apk')
                self.reject_failed_bundle(root, env, command, archive, original)
                self.run_command(root, env, *command)
                with tarfile.open(archive) as current:
                    new_apk = current.extractfile(f'blent-{version}/blent.apk').read()
                self.assertNotEqual(new_apk, old_apk)
                self.assertEqual(new_apk, b'retry-apk')

    def archive_fixture(self, root, path):
        if path == 'local':
            env, version = fixture(root, 'relative', False)
            tools = 'tools'
            command = ('make', 'dist-local', 'LIBEVDI=fixture.so')
        else:
            from test_packages import PackageTest
            version = test_notices.NoticeTest().copy_sources(root)
            PackageTest().portable_fixture(root)
            tools = 'bin'
            env = dict(os.environ, PATH=f'{root / tools}{os.pathsep}{os.environ["PATH"]}', HOME=str(root / 'home'))
            command = ('bash', 'scripts/build-release.sh')
        env['BLENT_T2397_REAL_TAR'] = shutil.which('tar')
        write(root, 'android/gradlew', """#!/bin/sh
if [ "${BLENT_T2397_FAILURE:-}" = apk ]; then
    printf 'apk\\n' > failed-step
    exit 42
fi
""", executable=True)
        write(root, f'{tools}/tar', """#!/bin/sh
failure=${BLENT_T2397_FAILURE:-}
case "$failure:$3" in
    stage:--no-recursion)
        printf '%s\\n' "$failure" > failed-step
        exit 42
        ;;
    interrupt:-czf|invalid:-czf)
        printf '%s\\n' "$failure" > failed-step
        printf 'incomplete candidate' > "$4"
        if [ "$failure" = interrupt ]; then kill -TERM "$$"; fi
        exit 0
        ;;
esac
exec "$BLENT_T2397_REAL_TAR" "$@"
""", executable=True)
        return env, version, command

    def reject_failed_bundle(self, root, env, command, archive, original):
        tree = set(archive.parent.iterdir())
        for failure in ('stage', 'apk', 'interrupt', 'invalid'):
            with self.subTest(failure=failure):
                archive.write_bytes(original)
                invalid = dict(env, BLENT_T2397_FAILURE=failure)
                marker = root / 'failed-step'
                marker.unlink(missing_ok=True)
                result = subprocess.run(command, cwd=root, env=invalid, capture_output=True, text=True)
                self.assertEqual(marker.read_text().strip(), failure, result.stdout + result.stderr)
                self.assertNotEqual(result.returncode, 0, 'T2397: incomplete archive was accepted')
                self.assertTrue(archive.read_bytes() == original, 'T2397: prior complete archive was replaced')
                self.assertEqual(set(archive.parent.iterdir()), tree, 'T2397: candidate archive was retained')

    def test_t1645_obsolete_and_invalid_install_arguments_have_no_effects(self):
        for arguments in [['--binaries-only', 'installed'], ['--unknown'],
                          ['--user-install'], ['--user-install', ''], ['--user-install', 'installed', 'extra']]:
            with self.subTest(arguments=arguments), tempfile.TemporaryDirectory() as temp:
                root = Path(temp)
                env, _ = fixture(root, 'relative', True)
                source = (root / 'scripts/install.sh').read_text().removesuffix('main "$@"\n')
                source += '\ninstall_deps() { touch effect; }\ninstall_files() { touch effect; }\n'
                source += 'install_binaries() { touch effect; }\ncheck_deps() { :; }\n'
                source += 'build_if_needed() { :; }\nsystem_setup() { touch effect; }\nmain "$@"\n'
                write(root, 'scripts/rejection-fixture.sh', source)
                result = subprocess.run(['bash', 'scripts/rejection-fixture.sh', *arguments],
                                        cwd=root, env=env, capture_output=True, text=True)
                self.assertNotEqual(result.returncode, 0, 'T1645: obsolete/invalid arguments accepted')
                self.assertFalse((root / 'effect').exists(), 'T1645: rejected arguments caused installation')
                self.assertFalse((root / 'installed').exists())

    def test_t1645_no_arguments_preserve_full_install_sequence(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            env, _ = fixture(root, 'relative', False)
            source = (root / 'scripts/install.sh').read_text().removesuffix('main "$@"\n')
            steps = ['install_deps', 'check_deps', 'build_if_needed', 'install_files',
                     'system_setup', 'check_path']
            for step in steps:
                source += f'\n{step}() {{ echo {step} >> steps; }}\n'
            write(root, 'scripts/full-fixture.sh', source + '\nmain "$@"\n')
            self.run_command(root, env, 'bash', 'scripts/full-fixture.sh')
            self.assertEqual((root / 'steps').read_text().splitlines(), steps)

    def test_t336_prebuilt_install_uses_bundle_without_cargo(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            env, _ = fixture(root, 'relative', True)
            for name in ['blent', 'blent-gui', 'blent-audio', 'blent-usb-broker', 'blent-usb-io', 'evdi_helper']:
                write(root, 'bin/' + name, '#!/bin/sh\necho prebuilt\n', True)
            installed = root / 'installed'
            self.run_command(root, env, 'bash', 'scripts/install.sh', '--user-install', str(installed))
            self.assertEqual(self.run_command(root, env, str(installed / 'blent')), 'prebuilt\n')
            self.assertFalse((root / 'cargo.log').exists())


if __name__ == '__main__':
    unittest.main()
