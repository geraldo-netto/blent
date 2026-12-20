"""T308: portable launch, service paths, closure and malformed packaging inputs."""
import hashlib
import importlib.util
import io
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

REPO = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO / 'packaging/appimage'))
import elf
import tools
import sources
import build
import ffmpeg_bundle
import autostart_fixture


class AppImageTest(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix='blent-image space-')
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.app = self.root / 'source.AppDir'
        (self.app / 'usr/bin').mkdir(parents=True)
        self.write(self.app / 'AppRun', (REPO / 'packaging/appimage/AppRun').read_text())
        self.env = dict(os.environ, HOME=str(self.root / 'home'), APPDIR=str(self.app),
                        XDG_DATA_HOME=str(self.root / 'data % $'), XDG_CONFIG_HOME=str(self.root / 'config'),
                        BLENT_TEST_OUTPUT=str(self.root / 'output'))
        self.env.pop('APPIMAGE', None)
        self.env.pop('BLENT_APPIMAGE_LAUNCHER', None)
        self.env.pop('LD_LIBRARY_PATH', None)

    def write(self, path, text):
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)
        path.chmod(0o755)
        return path

    def invoke(self, *args, env=None):
        return subprocess.run([str(self.app / 'AppRun'), *args], env=env or self.env,
                              capture_output=True, text=True, timeout=20)

    def test_t308_dispatch_uses_stable_outer_path_without_global_loader_overrides(self):
        script = '#!/bin/sh\nprintf "%s\\n" "$0" "$BLENT_APPIMAGE_LAUNCHER" "$APPIMAGE_EXTRACT_AND_RUN" "${LD_LIBRARY_PATH-unset}" "$@"\n'
        for name in ('blent', 'blent-gui', 'bash'):
            self.write(self.app / 'usr/bin' / name, script)
        outer = self.write(self.root / 'outer %h.AppImage', '#!/bin/sh\nexit 0\n')
        for arguments, program in [((), 'blent-gui'), (('--gui', 'arg'), 'blent-gui'),
                                   (('--daemon', 'status'), 'blent'), (('status',), 'blent'),
                                   (('--install-user',), 'bash')]:
            with self.subTest(arguments=arguments):
                result = self.invoke(*arguments, env=dict(self.env, APPIMAGE=str(outer)))
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(result.stdout.splitlines()[:4],
                                 [str(self.app / 'usr/bin' / program), str(outer), '1', 'unset'])
        self.assertIn(str(self.app / 'AppRun'), self.invoke('status').stdout)

    def test_t2117_posix_launcher_dispatches_identically_under_bash(self):
        # The collector traces Bash only; AppRun's /bin/sh runs stay untraced.
        script = '#!/bin/sh\nprintf "%s\\n" "$0" "$BLENT_APPIMAGE_LAUNCHER" "$APPDIR"\n'
        for name in ('blent', 'blent-gui'):
            self.write(self.app / 'usr/bin' / name, script)
        outer = self.write(self.root / 'outer.AppImage', '#!/bin/sh\nexit 0\n')
        for appdir, launcher in [(str(self.app), str(outer)),
                                 (str(self.root / 'elsewhere'), str(self.app / 'AppRun')),
                                 (None, str(self.app / 'AppRun'))]:
            with self.subTest(appdir=appdir):
                env = dict(self.env, APPIMAGE=str(outer))
                if appdir is None:
                    env.pop('APPDIR')
                else:
                    env['APPDIR'] = appdir
                outputs = [subprocess.run([*shell, str(self.app / 'AppRun'), 'status'], env=env,
                                          capture_output=True, text=True, timeout=20)
                           for shell in (['sh'], ['bash'])]
                for result in outputs:
                    self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(outputs[0].stdout, outputs[1].stdout)
                self.assertEqual(outputs[1].stdout.splitlines(),
                                 [str(self.app / 'usr/bin/blent'), launcher, str(self.app)])

    def installer_fixture(self):
        build.stage_metadata(REPO, self.app)
        self.assertEqual((self.app / 'usr/share/blent/gpu-boot-order.sh').read_bytes(),
                         (REPO / 'scripts/gpu-boot-order.sh').read_bytes(), 'T700: AppImage GPU ordering missing')
        self.assertEqual((self.app / 'usr/share/blent/config-file.sh').read_bytes(),
                         (REPO / 'scripts/config-file.sh').read_bytes(), 'T2283: missing config publisher')
        (self.app / 'usr/bin/bash').symlink_to('/bin/bash')
        self.write(self.app / 'usr/bin/blent', '#!/bin/sh\nprintf "%s\\n" "${BLENT_TEST_STATE-blent is not running}"\n')
        self.write(self.app / 'usr/bin/systemctl', '#!/bin/sh\nexit 0\n')

    def test_t308_user_registration_has_stable_quoted_paths_and_preserves_settings(self):
        self.installer_fixture()
        result = self.invoke('--install-user')
        self.assertEqual(result.returncode, 0, result.stderr)
        launcher = Path(self.env['XDG_DATA_HOME']) / 'blent/appimage/Blent.AppDir/AppRun'
        unit = (Path(self.env['XDG_CONFIG_HOME']) / 'systemd/user/blent.service').read_text()
        self.assertIn('# BLENT_APPIMAGE_PATH_HEX=' + str(launcher).encode().hex(), unit)
        self.assertNotIn(str(self.app), unit)
        self.assertIn(str(launcher).replace('%', '%%'), unit)
        desktop = (Path(self.env['XDG_DATA_HOME']) / 'applications/blent.desktop').read_text()
        self.assertIn('"--gui"', desktop)
        self.assertTrue(launcher.is_file())
        link = Path(self.env['HOME']) / '.local/bin/blent'
        self.assertTrue(link.is_symlink())
        link.unlink()
        link.mkdir()
        self.assertNotEqual(self.invoke('--install-user').returncode, 0)
        self.assertEqual(list(link.iterdir()), [])
        link.rmdir()
        self.assertEqual(self.invoke('--install-user').returncode, 0)

    def assert_theme_icon(self, name):
        icons = Path(self.env['XDG_DATA_HOME']) / 'icons'
        lookup = """import gi, sys
gi.require_version('Gtk', '3.0')
from gi.repository import Gtk
theme = Gtk.IconTheme.new()
theme.set_search_path([sys.argv[1], '/usr/share/icons'])
theme.set_custom_theme('hicolor')
icon = theme.lookup_icon(sys.argv[2], 48, 0)
print(icon.get_filename() if icon else 'missing')
"""
        found = subprocess.check_output(['/usr/bin/python3', '-c', lookup, str(icons), name],
                                        text=True, env=self.env).strip()
        expected = icons / 'hicolor/scalable/apps' / f'{name}.svg'
        self.assertEqual(found, str(expected))
        self.assertEqual(expected.read_bytes(), (REPO / 'packaging/icons' / expected.name).read_bytes())

    def test_t1817_registration_refreshes_preexisting_taskbar_icon_cache(self):
        self.installer_fixture()
        theme = Path(self.env['XDG_DATA_HOME']) / 'icons/hicolor'
        apps = theme / 'scalable/apps'
        apps.mkdir(parents=True)
        shutil.copyfile(REPO / 'packaging/icons/blent.svg', apps / 'unrelated.svg')
        subprocess.run(['gtk-update-icon-cache', '-t', str(theme)], check=True, env=self.env)
        result = self.invoke('--install-user')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assert_theme_icon('blent')

    def test_t1818_registered_tablet_mode_icon_matches_tray_asset(self):
        self.installer_fixture()
        result = self.invoke('--install-user')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assert_theme_icon('blent-pen')

    def test_t308_registration_rejects_running_daemon_and_unknown_options(self):
        self.installer_fixture()
        running = self.invoke('--install-user', env=dict(self.env, BLENT_TEST_STATE='blent is running (PID: 123)'))
        self.assertNotEqual(running.returncode, 0)
        self.assertFalse(Path(self.env['XDG_DATA_HOME']).exists())
        self.assertNotEqual(self.invoke('--install-user', '--unknown').returncode, 0)
        for home in ('', 'relative'):
            self.assertNotEqual(self.invoke('--install-user', env=dict(self.env, HOME=home)).returncode, 0)

    def test_t551_gui_upgrade_uses_registered_distribution_and_retains_rollback(self):
        self.installer_fixture()
        gui = Path(self.env['HOME']) / '.local/bin/blent-gui'
        legacy = '#!/bin/sh\nprintf "legacy GUI\\n"\n'
        self.write(gui, legacy)
        self.write(self.app / 'usr/bin/blent-gui', '#!/bin/sh\nprintf "%s\\n" "new GUI" "$@"\n')
        destination = Path(self.env['XDG_DATA_HOME']) / 'blent/appimage'
        for _ in range(2):
            result = self.invoke('--install-user')
            self.assertEqual(result.returncode, 0, result.stderr)
            output = subprocess.check_output([gui, 'space value', '$HOME'], env=self.env, text=True)
            self.assertEqual(output.splitlines(), ['new GUI', 'space value', '$HOME'], 'T551: stale GUI')
        backups = list(destination.glob('gui-backup.*/blent-gui'))
        self.assertEqual(len(backups), 1)
        self.assertEqual(backups[0].read_text(), legacy)
        outer = self.write(self.root / 'image with spaces.AppImage', '#!/bin/sh\nprintf "%s\\n" "image GUI" "$@"\n')
        result = self.invoke('--install-user', env=dict(self.env, APPIMAGE=str(outer)))
        self.assertEqual(result.returncode, 0, result.stderr)
        outer.unlink()
        shutil.rmtree(self.app)
        output = subprocess.check_output([gui, 'literal argument'], env=self.env, text=True)
        self.assertEqual(output.splitlines(), ['image GUI', '--gui', 'literal argument'])

    def test_t551_gui_registration_preserves_unrelated_symlink_target_and_rejects_directory(self):
        self.installer_fixture()
        target = self.write(self.root / 'unrelated program', '#!/bin/sh\nexit 17\n')
        gui = Path(self.env['HOME']) / '.local/bin/blent-gui'
        gui.parent.mkdir(parents=True)
        gui.symlink_to(target)
        result = self.invoke('--install-user')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(target.read_text(), '#!/bin/sh\nexit 17\n')
        self.assertNotEqual(gui.resolve(), target)
        backups = list((Path(self.env['XDG_DATA_HOME'])/'blent/appimage').glob('gui-backup.*/blent-gui'))
        self.assertEqual(len(backups), 1)
        self.assertEqual(backups[0].readlink(), target)
        gui.unlink()
        gui.mkdir()
        result = self.invoke('--install-user')
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(list(gui.iterdir()), [])

    def test_t551_failed_gui_link_restores_the_previous_launcher(self):
        self.installer_fixture()
        gui = Path(self.env['HOME']) / '.local/bin/blent-gui'
        self.write(gui, '#!/bin/sh\nprintf "previous GUI\\n"\n')
        self.write(self.app / 'usr/bin/ln', '#!/bin/sh\n[ "$1" != -sT ] || exit 1\nexec /usr/bin/ln "$@"\n')
        result = self.invoke('--install-user')
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(subprocess.check_output([gui], text=True), 'previous GUI\n')

    def t1961_registration(self):
        data = Path(self.env['XDG_DATA_HOME'])
        config = Path(self.env['XDG_CONFIG_HOME'])
        local = Path(self.env['HOME']) / '.local/bin'
        installed = data / 'blent/appimage'
        theme = data / 'icons/hicolor'
        return [installed / name for name in ('Blent.AppImage', 'Blent.AppDir/version', 'blent', 'blent-gui', 'gui-launcher')] + [
            config / 'systemd/user/blent.service', config / 'autostart/blent.desktop',
            data / 'applications/blent.desktop', local / 'blent', local / 'blent-gui',
            theme / 'scalable/apps/blent.svg', theme / 'scalable/apps/blent-pen.svg', theme / 'icon-theme.cache']

    @staticmethod
    def t1961_snapshot(path):
        if path.is_symlink():
            return ('link', path.readlink())
        if path.is_file():
            return ('file', path.stat().st_mode, path.read_bytes())
        return ('absent',)

    def t1961_route_switch(self, from_image):
        self.installer_fixture()
        reloads = self.root / 'systemd-reload.log'
        self.env['T1961_RELOAD_LOG'] = str(reloads)
        self.write(self.app / 'usr/bin/systemctl', '''#!/bin/sh
if [ "$*" = '--user daemon-reload' ]; then
    printf 'reload\\n' >> "$T1961_RELOAD_LOG"
fi
''')
        old_image = self.write(self.root / 'old.AppImage', '#!/bin/sh\nprintf "old image\\n"\n')
        (self.app / 'version').write_text('old AppDir')
        old_env = dict(self.env, APPIMAGE=str(old_image)) if from_image else self.env
        result = self.invoke('--install-user', env=old_env)
        self.assertEqual(result.returncode, 0, result.stderr)
        paths = self.t1961_registration()
        if from_image:
            paths[1].parent.mkdir()
            paths[1].write_text('previous dormant AppDir')
        before = {path: self.t1961_snapshot(path) for path in paths}
        new_image = self.write(self.root / 'new.AppImage', '#!/bin/sh\nprintf "candidate image\\n"\n')
        (self.app / 'version').write_text('candidate AppDir')
        candidate_env = self.env if from_image else dict(self.env, APPIMAGE=str(new_image))
        script = '''#!/bin/bash
if [[ ${@: -1} == "$XDG_CONFIG_HOME/autostart/blent.desktop" && ${@: -2:1} == */.blent.* ]]; then
    echo 'T1961 late registration fault' >&2
    exit 42
fi
exec /usr/bin/mv "$@"
'''
        self.write(self.app / 'usr/bin/mv', script)
        failed = self.invoke('--install-user', env=candidate_env)
        self.assertNotEqual(failed.returncode, 0)
        self.assertIn('T1961 late registration fault', failed.stderr)
        self.assertEqual({path: self.t1961_snapshot(path) for path in paths}, before)
        self.assertEqual(reloads.read_text(), 'reload\n')
        self.assertEqual(len(list((paths[0].parent).glob('gui-backup.*/blent-gui'))), 0)

    def test_t1961_failed_image_switch_restores_appdir_registration(self):
        self.t1961_route_switch(from_image=False)

    def test_t1961_failed_appdir_switch_restores_image_registration(self):
        self.t1961_route_switch(from_image=True)

    def test_t1961_killed_registration_recovers_on_next_attempt(self):
        self.installer_fixture()
        outer = self.write(self.root / 'old.AppImage', '#!/bin/sh\nexit 0\n')
        image_env = dict(self.env, APPIMAGE=str(outer))
        self.assertEqual(self.invoke('--install-user', env=image_env).returncode, 0)
        paths = self.t1961_registration()
        before = {path: self.t1961_snapshot(path) for path in paths}
        (self.app / 'version').write_text('candidate AppDir')
        self.write(self.app / 'usr/bin/mv', '''#!/bin/bash
if [[ ${@: -1} == "$XDG_CONFIG_HOME/autostart/blent.desktop" ]]; then
    /usr/bin/kill -KILL 0
fi
exec /usr/bin/mv "$@"
''')
        killed = subprocess.run([str(self.app / 'AppRun'), '--install-user'], env=self.env,
                                start_new_session=True, capture_output=True, timeout=20)
        self.assertEqual(killed.returncode, -9)
        self.assertNotEqual(self.t1961_snapshot(paths[5]), before[paths[5]])
        (self.app / 'usr/bin/mv').unlink()
        self.write(self.app / 'usr/bin/cat', '#!/bin/sh\necho "T1961 retry stops before image publication" >&2\nexit 42\n')
        retry = self.invoke('--install-user', env=image_env)
        self.assertNotEqual(retry.returncode, 0)
        self.assertIn('T1961 retry stops before image publication', retry.stderr)
        self.assertEqual({path: self.t1961_snapshot(path) for path in paths}, before)
        self.assertFalse((paths[0].parent / '.registration.in-progress').exists())
        self.assertEqual(list(self.root.rglob('.blent.*')), [])

    def test_t1961_incomplete_rollback_keeps_exact_predecessors_for_retry(self):
        self.installer_fixture()
        self.assertEqual(self.invoke('--install-user').returncode, 0)
        paths = self.t1961_registration()
        before = {path: self.t1961_snapshot(path) for path in paths}
        outer = self.write(self.root / 'candidate.AppImage', '#!/bin/sh\nexit 0\n')
        image_env = dict(self.env, APPIMAGE=str(outer))
        mover = self.write(self.app / 'usr/bin/mv', '''#!/bin/bash
case "${@: -2:1}|${@: -1}" in
    */.blent.*"|$XDG_CONFIG_HOME/autostart/blent.desktop") exit 42 ;;
    */.blent-restore.*/file"|$XDG_CONFIG_HOME/systemd/user/blent.service") exit 43 ;;
esac
exec /usr/bin/mv "$@"
''')
        failed = self.invoke('--install-user', env=image_env)
        self.assertNotEqual(failed.returncode, 0)
        self.assertIn('AppImage rollback incomplete', failed.stderr)
        recovery = paths[0].parent / '.registration.in-progress'
        self.assertTrue(recovery.is_dir())
        self.assertNotEqual(self.t1961_snapshot(paths[5]), before[paths[5]])
        mover.unlink()
        self.write(self.app / 'usr/bin/cat', '#!/bin/sh\nexit 42\n')
        self.assertNotEqual(self.invoke('--install-user', env=image_env).returncode, 0)
        self.assertEqual({path: self.t1961_snapshot(path) for path in paths}, before)
        self.assertFalse(recovery.exists())

    def test_t308_image_copy_survives_source_deletion_and_keeps_preferences(self):
        self.installer_fixture()
        outer = self.write(self.root / 'download.AppImage', '#!/bin/sh\nprintf "stable image\\n"\n')
        env = dict(self.env, APPIMAGE=str(outer), XDG_DATA_HOME='relative-is-ignored')
        result = self.invoke('--install-user', env=env)
        self.assertEqual(result.returncode, 0, result.stderr)
        outer.unlink()
        installed = Path(self.env['HOME']) / '.local/share/blent/appimage/Blent.AppImage'
        self.assertEqual(subprocess.check_output([installed], text=True), 'stable image\n')

    def test_t308_stock_wrappers_reject_unknown_programs_and_preserve_arguments(self):
        for name in ('ffmpeg', 'ffprobe', 'adb'):
            target = self.app / 'usr/libexec' / name
            self.write(target, '#!/bin/sh\nprintf "%s\\n" "$@" "$LD_LIBRARY_PATH"\n')
            wrapper = self.write(self.app / 'usr/bin' / name, elf.stock_wrapper(name))
            result = subprocess.run([wrapper, 'space value', '$HOME'], env=self.env, capture_output=True, text=True)
            self.assertEqual(result.stdout.splitlines()[:2], ['space value', '$HOME'])
            self.assertIn(str(self.app / 'usr/lib'), result.stdout)
        for value in ('', '../ffmpeg', 'ffmpeg\n', 'a' * 4096):
            with self.assertRaises(ValueError):
                elf.stock_wrapper(value)

    def test_t308_invalid_elf_names_and_abi_fail_closed(self):
        for name in ('../bad', '/', '..', 'a' * 201, 'foo\nbar'):
            with patch.object(elf, 'run', return_value=f'(NEEDED) Shared library: [{name}]'):
                with self.assertRaises(ValueError):
                    elf.needed('fixture')
        with patch.object(elf, 'run', return_value='(NEEDED) Shared library: [libc.so.6]'):
            self.assertEqual(elf.needed('fixture'), ['libc.so.6'])
        for version in ('2.36', '2.35', '2.2.5'):
            with patch.object(elf, 'run', return_value='GLIBC_' + version):
                elf.verify_abi('fixture', require_version=True)
        with patch.object(elf, 'run', return_value='GLIBC_2.37'):
            with self.assertRaises(ValueError):
                elf.verify_abi('fixture', require_version=True)
        with self.assertRaises(ValueError):
            elf.discover('missing.so', {}, self.root, {}, [])

    def test_t2396_appimage_stage_checks_program_abi_evidence_and_dependency_floor(self):
        for name, symbols, valid in [('blent-gui', '', False), ('libevdi.so.1.15.0', '', True),
                                     ('libevdi.so.1.15.0', 'GLIBC_2.9 GLIBC_2.37', False),
                                     ('blent-gui', 'GLIBC_2.9 GLIBC_2.36', True)]:
            with self.subTest(name=name, symbols=symbols):
                self.check_appimage_abi_stage(name, symbols, valid)

    def check_appimage_abi_stage(self, name, symbols, valid):
        prefix = Path(tempfile.mkdtemp(dir=self.root))
        payload = build.Payload(REPO / 'packaging/linux-payload.conf')
        for shipped in [*payload.programs, payload.library]:
            self.write(prefix / 'bin' / shipped, 'fixture')
        with patch.object(build.ffmpeg_bundle, 'verify'), patch.object(build, 'stage_stock', return_value=[]), \
                patch.object(build.ffmpeg_bundle, 'isolate_codecs'), patch.object(build.ffmpeg_identity, 'write'), \
                patch.object(build, 'stage_metadata'), patch.object(build.elf, 'set_app_rpath'), \
                patch.object(build.elf, 'check_loaded'), patch.object(build.elf, 'closure', return_value={}), \
                patch.object(build.elf, 'run', side_effect=lambda command:
                             symbols if Path(command[-1]).name == name else 'GLIBC_2.36'):
            if valid:
                self.assertEqual(build.stage(REPO, prefix, prefix / 'stage', prefix)[0], Path('/bin/bash'))
            else:
                with self.assertRaisesRegex(ValueError, name):
                    build.stage(REPO, prefix, prefix / 'stage', prefix)

    def test_t308_dependency_closure_terminates_cycles_and_excludes_host_glibc(self):
        source = self.write(self.root / 'libfixture.so', 'ELF fixture')
        destination = self.root / 'lib'
        destination.mkdir()
        with patch.object(elf, 'library_index', return_value={'libfixture.so': source}), \
             patch.object(elf, 'run', return_value=''), patch.object(elf, 'verify_abi'), \
             patch.object(elf, 'needed', return_value=['libfixture.so', 'libc.so.6', 'libnvidia-glcore.so.1']):
            found = elf.closure([source], destination)
        self.assertEqual(found, {'libfixture.so': source})
        self.assertEqual(list(destination.iterdir()), [destination / 'libfixture.so'])

    def test_t308_pinned_tool_validation_download_and_bounds(self):
        data = b'verified fixture'
        entry = dict(url='https://github.com/AppImage/fixture', sha256=hashlib.sha256(data).hexdigest())
        target = self.root / 'tool'
        with patch.object(tools.urllib.request, 'urlopen', return_value=io.BytesIO(data)):
            tools.download(entry, target)
        self.assertEqual(target.read_bytes(), data)
        with patch.object(tools.urllib.request, 'urlopen', return_value=io.BytesIO(b'wrong')):
            with self.assertRaises(ValueError):
                tools.download(entry, target)
        self.assertEqual(target.read_bytes(), data)
        for invalid in ({}, dict(entry, sha256='0' * 63), dict(entry, url='http://example.invalid/tool')):
            with self.assertRaises(ValueError):
                tools.validate(invalid)
        class Oversized:
            def read(self, _):
                return b'x' * (64 * 1024 * 1024 + 1)
        with self.assertRaises(ValueError):
            tools.transfer(Oversized(), io.BytesIO())

    def test_t308_daemon_extraction_survives_gui_exit(self):
        outer = self.write(self.root / 'outer image', (REPO / 'scripts/tests/appimage_lifetime_fixture.py').read_text())
        daemon = """#!/usr/bin/env python3
import os,time
from pathlib import Path
root=Path(os.environ['BLENT_TEST_OUTPUT'])
root.write_text(os.environ['APPDIR'])
while not root.with_suffix('.stop').exists(): time.sleep(0.01)
root.with_suffix('.alive').write_text(str(Path(os.environ['APPDIR']).is_dir()))
"""
        gui = """#!/usr/bin/env python3
import os,subprocess,time
from pathlib import Path
subprocess.Popen([os.environ['BLENT_APPIMAGE_LAUNCHER'], 'start'], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
root=Path(os.environ['BLENT_TEST_OUTPUT'])
for _ in range(1000):
    if root.exists(): break
    time.sleep(0.01)
else: raise SystemExit('daemon did not start')
root.with_suffix('.gui').write_text(os.environ['APPDIR'])
"""
        self.write(self.app / 'usr/bin/blent', daemon)
        self.write(self.app / 'usr/bin/blent-gui', gui)
        env = dict(self.env, BLENT_TEST_TEMPLATE=str(self.app))
        result = subprocess.run([outer], env=env, capture_output=True, text=True, timeout=20)
        output = Path(self.env['BLENT_TEST_OUTPUT'])
        try:
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertFalse(Path(output.with_suffix('.gui').read_text()).exists())
            self.assertTrue(Path(output.read_text()).exists())
        finally:
            output.with_suffix('.stop').touch()
        import time
        for _ in range(1000):
            if output.with_suffix('.alive').exists(): break
            time.sleep(0.01)
        self.assertEqual(output.with_suffix('.alive').read_text(), 'True')

    def test_t308_autostart_redirect_and_nested_destination(self):
        self.installer_fixture()
        self.write(self.app / 'usr/bin/systemctl', '#!/bin/sh\nexit 1\n')
        entry = Path(self.env['XDG_CONFIG_HOME']) / 'autostart/blent.desktop'
        self.write(entry, '[Desktop Entry]\nType=Application\nExec=/old/blent start\nHidden=true\n')
        result = self.invoke('--install-user')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('Hidden=true', entry.read_text())
        self.assertNotIn('/old/blent', entry.read_text())
        self.write(self.app / 'usr/bin/systemctl', '#!/bin/sh\nexit 0\n')
        self.assertEqual(self.invoke('--install-user').returncode, 0)
        # T536 keeps a service login trigger, replacing the obsolete direct
        # launch (and its Hidden=true), so only the installed service can run.
        self.assertEqual(entry.read_text(), (REPO / 'scripts/blent-service-autostart.desktop').read_text())
        result = self.invoke('--install-user', env=dict(self.env, XDG_DATA_HOME=str(self.app / 'nested')))
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('outside', result.stderr)

    def test_t536_registration_preserves_managed_login_without_graphical_target(self):
        self.installer_fixture()
        state = autostart_fixture.manager(self.root, self.env, self.app / 'usr/bin/systemctl')
        self.env['PATH'] = str(self.app / 'usr/bin') + ':/usr/bin:/bin'
        entry = Path(self.env['XDG_CONFIG_HOME']) / 'autostart/blent.desktop'
        for enabled in [False, True]:
            if enabled:
                (state / 'enabled').touch()
            for attempt in range(2):
                result = self.invoke('--install-user')
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(entry.exists(), enabled, 'T536: registration lost the desktop service launch')
                self.assertFalse((state / 'launches').exists(), 'T536: registration started streaming')
        self.assertEqual(autostart_fixture.login(entry, self.env, 1), 'daemon\n')
        self.assertEqual(autostart_fixture.login(entry, self.env, 2), 'daemon\n')

    def test_t308_loader_index_and_commands(self):
        with patch.object(elf, 'run', return_value=' libX.so.1 (libc6,x86-64) => /lib/libX.so.1\ninvalid\n'):
            self.assertEqual(elf.library_index(), {'libX.so.1': Path('/lib/libX.so.1')})
        with patch.object(elf.subprocess, 'run') as command:
            elf.set_app_rpath('binary')
            elf.set_app_rpath('helper', helper=True)
            self.assertIn('$ORIGIN:', command.call_args.args[0][3])
        with patch.object(elf, 'run', return_value='resolved'):
            self.assertEqual(elf.check_loaded('fixture'), 'resolved')
        with patch.object(elf, 'run', return_value='libfoo => not found'):
            with self.assertRaises(ValueError): elf.check_loaded('fixture')
        self.assertEqual(elf.run(['/bin/echo', 'fixture']).strip(), 'fixture')

    def test_t308_pinned_cache_and_malformed_metadata_fuzz(self):
        entry = dict(url='https://github.com/AppImage/fixture', sha256=hashlib.sha256(b'fixture').hexdigest())
        (self.root / 'tools.json').write_text(json.dumps({'tool': entry}))
        target = self.write(self.root / 'tool', 'fixture')
        with patch.object(tools, '__file__', str(self.root / 'tools.py')):
            self.assertEqual(tools.prepare(self.root), {'tool': target})
            target.write_text('corrupt')
            with patch.object(tools.urllib.request, 'urlopen', return_value=io.BytesIO(b'fixture')):
                tools.prepare(self.root)
        import random
        rng = random.Random(308)
        for _ in range(256):
            value = rng.choice([None, False, [], 42, {'sha256': rng.randbytes(16).hex()}, {'sha256': '0'*64, 'url': None}])
            with self.assertRaises(ValueError): tools.validate(value)

    def test_t308_source_descriptor_corruption_and_path_bounds(self):
        good = 'Checksums-Sha256:\n ' + 'a'*64 + ' 123 file.tar.xz\nOther: value\n'
        self.assertEqual(sources.source_checksums(good), [('file.tar.xz', 'a'*64)])
        for value in ('', good.replace('123', '-1'), good.replace('file.tar.xz', '../escape'),
                      good.replace('file.tar.xz', '..'), good.replace('a'*64, 'x'*64)):
            with self.assertRaises(ValueError): sources.source_checksums(value)

    def test_t308_source_collection_uses_exact_version_and_checksums(self):
        cache = self.root / 'cache'
        cache.mkdir()
        destination = self.root / 'sources'
        destination.mkdir()
        archive = cache / 'fixture.tar.xz'
        archive.write_bytes(b'fixture')
        descriptor = cache / 'fixture_1.0.dsc'
        descriptor.write_text('Checksums-Sha256:\n ' + tools.digest(archive) + ' 7 fixture.tar.xz\n')
        with patch.object(sources.subprocess, 'run') as command:
            sources.download_debian_source('fixture', '1:1.0', cache, destination)
            self.assertIn('fixture=1:1.0', command.call_args.args[0])
            self.assertEqual((destination / archive.name).read_bytes(), b'fixture')
            archive.write_bytes(b'corrupt')
            with self.assertRaises(ValueError):
                sources.download_debian_source('fixture', '1:1.0', cache, destination)

    def test_t308_crate_sources_preserve_notices(self):
        source = self.root / 'crate'
        source.mkdir()
        self.write(source / 'Cargo.toml', '[package]')
        self.write(source / 'LICENSE', 'copyright fixture')
        self.write(source / 'licenses/extra.txt', 'another license')
        destination = self.root / 'sources'
        destination.mkdir()
        notices = self.root / 'notices'
        notices.mkdir()
        package = dict(id='fixture-id', source='registry', name='fixture', version='1.0', license='MIT', license_file=None, manifest_path=str(source/'Cargo.toml'))
        selection = [dict(package=package, build_manifests=['host/Cargo.toml'])]
        with patch.object(sources, 'release_packages', return_value=selection):
            records = sources.rust_sources(REPO, destination, notices)
        self.assertEqual(records[0]['name'], 'fixture')
        self.assertEqual((notices / 'fixture-1.0/LICENSE').read_text(), 'copyright fixture')
        self.assertTrue((notices / 'fixture-1.0/licenses/extra.txt').exists())

    def test_t308_package_ownership_and_evdi_provenance(self):
        from types import SimpleNamespace
        with patch.object(sources.subprocess, 'run', return_value=SimpleNamespace(returncode=0, stdout='fixture:amd64: /usr/bin/tool')):
            self.assertEqual(sources.package_for(Path('/usr/bin/tool')), 'fixture:amd64')
        with patch.object(sources.subprocess, 'run', return_value=SimpleNamespace(returncode=1)):
            with self.assertRaises(ValueError): sources.package_for(Path('/usr/bin/missing'))
        with patch.object(sources, 'run', return_value='fixture\t1.0'):
            self.assertEqual(sources.package_info('fixture'), ('fixture', '1.0'))
        with patch.object(sources, 'run', return_value='fixture\t../version'):
            with self.assertRaises(ValueError): sources.package_info('fixture')
        for revision, dirty in [('wrong', ''), ('2713cd41932f2bd8697953a205862a68a966b5ba', ' M tracked')]:
            with patch.object(sources, 'run', side_effect=[revision, dirty]):
                with self.assertRaises(ValueError): sources.verify_evdi(REPO, self.root)
        with patch.object(sources, 'run', side_effect=['2713cd41932f2bd8697953a205862a68a966b5ba', '']):
            self.assertEqual(len(sources.verify_evdi(REPO, self.root)), 40)

    def test_t308_version_argument_bounds(self):
        for version in ('../escape', '', '-1.2.3', '1.2', '1.2.3/dir'):
            with patch.object(sys, 'argv', ['build.py', '--bundle', '/bundle', '--output', '/output', '--version=' + version]):
                with patch('sys.stderr', io.StringIO()), self.assertRaises(SystemExit):
                    build.arguments()
        with patch.object(sys, 'argv', ['build.py', '--bundle', '/bundle', '--output', '/output', '--version=1.2.3']):
            self.assertEqual(build.arguments().version, '1.2.3')

    def test_t308_interrupted_install_preserves_previous_directory(self):
        self.installer_fixture()
        self.assertEqual(self.invoke('--install-user').returncode, 0)
        installed = Path(self.env['XDG_DATA_HOME']) / 'blent/appimage/Blent.AppDir'
        sentinel = installed / 'sentinel'
        sentinel.write_text('previous installation')
        self.write(self.app / 'usr/bin/mv', '#!/bin/sh\ncase "$2" in */.appdir.*) exit 17 ;; esac\nexec /usr/bin/mv "$@"\n')
        result = self.invoke('--install-user')
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(sentinel.read_text(), 'previous installation')
        self.assertFalse(installed.with_suffix('.AppDir.previous').exists())
        (self.app / 'usr/bin/mv').unlink()
        self.write(self.app / 'usr/bin/cp', '#!/bin/sh\nexit 17\n')
        self.assertNotEqual(self.invoke('--install-user').returncode, 0)
        self.assertEqual(sentinel.read_text(), 'previous installation')
        (self.app / 'usr/bin/cp').unlink()
        icon = self.app / 'usr/share/icons/hicolor/scalable/apps/blent.svg'
        icon.unlink()
        outer = self.write(self.root / 'image', 'image fixture')
        self.assertNotEqual(self.invoke('--install-user', env=dict(self.env, APPIMAGE=str(outer))).returncode, 0)
        self.assert_theme_icon('blent')
        installed.with_suffix('.AppDir.previous').mkdir()
        result = self.invoke('--install-user')
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('interrupted', result.stderr)

    def t497_archive(self, name, payload=b'fixture license', kind=tarfile.REGTYPE):
        output = io.BytesIO()
        with tarfile.open(fileobj=output, mode='w:gz') as archive:
            member = tarfile.TarInfo(name)
            member.type = kind
            member.size = len(payload) if kind == tarfile.REGTYPE else 0
            archive.addfile(member, io.BytesIO(payload))
        return output.getvalue()

    def test_t497_runtime_source_licenses_are_bounded_regular_files(self):
        destination, notices = self.root/'sources', self.root/'notices'
        destination.mkdir(); notices.mkdir()
        name = 'type2-runtime-20251108/LICENSE'
        for payload, kind, valid in [(b'fixture license', tarfile.REGTYPE, True),
                                      (b'x'*(1024*1024+1), tarfile.REGTYPE, False),
                                      (b'', tarfile.SYMTYPE, False)]:
            archive = self.t497_archive(name, payload, kind)
            entry = dict(url='https://example.invalid/runtime',
                         sha256=hashlib.sha256(archive).hexdigest(), license=name)
            inputs = {'appimage-runtime-20251108.tar.gz': entry}
            def download(_entry, target):
                self.assertEqual(_entry, entry)
                target.write_bytes(archive)
            with patch.object(sources.json, 'loads', return_value=inputs), \
                    patch.object(tools, 'fetch', side_effect=download):
                if valid:
                    row = sources.runtime_sources(destination, notices)
                    self.assertEqual(row['sha256'], tools.digest(destination/'appimage-runtime-20251108.tar.gz'))
                    self.assertEqual(row['dependencies'], inputs)
                    self.assertEqual((notices/'AppImage-runtime-LICENSE').read_bytes(), payload)
                else:
                    with self.assertRaisesRegex(ValueError, 'license'): sources.runtime_sources(destination, notices)

    def test_t497_runtime_dependency_sources_keep_pins_and_reject_license_links(self):
        destination, notices = self.root/'sources', self.root/'notices'
        destination.mkdir(); notices.mkdir()
        entry = dict(url='https://example.invalid/runtime.tar.gz', sha256='a'*64, license='runtime/LICENSE')
        manifest = self.root/'runtime-inputs.json'
        manifest.write_text(json.dumps({'runtime.tar.gz': entry}))
        def download(observed, target):
            self.assertEqual(observed, entry)
            target.write_bytes(self.t497_archive(entry['license']))
        with patch.object(sources, '__file__', str(self.root/'sources.py')), patch.object(tools, 'fetch', side_effect=download):
            self.assertEqual(sources.runtime_dependencies(destination, notices), {'runtime.tar.gz': entry})
            self.assertEqual((notices/'runtime.tar.gz.LICENSE').read_text(), 'fixture license')
            with patch.object(tools, 'fetch', side_effect=lambda _, target: target.write_bytes(self.t497_archive(entry['license'], kind=tarfile.SYMTYPE))):
                with self.assertRaisesRegex(ValueError, 'license'): sources.runtime_dependencies(destination, notices)
            for invalid in [dict(entry, url='file:///fixture'), dict(entry, sha256='invalid')]:
                manifest.write_text(json.dumps({'runtime.tar.gz': invalid}))
                with self.assertRaisesRegex(ValueError, 'pinned'): sources.runtime_dependencies(destination, notices)

    def test_t497_debian_sources_deduplicate_packages_but_preserve_binary_notices(self):
        destination, notices, cache = self.root/'sources', self.root/'notices', self.root/'cache'
        destination.mkdir(); notices.mkdir()
        copyright_file = self.write(self.root/'copyright', 'fixture license')
        copyfile = shutil.copyfile
        def copy_notice(source, target):
            self.assertTrue(str(source).startswith('/usr/share/doc/'))
            return copyfile(copyright_file, target)
        with patch.object(sources, 'package_for', side_effect=['one:amd64', 'two:amd64', 'one:amd64']), \
                patch.object(sources, 'package_info', return_value=('shared-source', '1:2.0')), \
                patch.object(sources.shutil, 'copyfile', side_effect=copy_notice), \
                patch.object(sources, 'download_debian_source') as download:
            rows = sources.debian_sources([Path('/one'), Path('/two'), Path('/one')], destination, notices, cache)
        self.assertEqual([row['package'] for row in rows], ['one:amd64', 'two:amd64'])
        download.assert_called_once_with('shared-source', '1:2.0', cache, destination)
        self.assertTrue(cache.is_dir())
        self.assertEqual({path.name for path in notices.iterdir()}, {'one_amd64.copyright', 'two_amd64.copyright'})

    def test_t497_corresponding_source_collection_mirrors_complete_manifest(self):
        destination, notices = self.root/'sources', self.root/'notices'
        with patch.object(sources, 'verify_evdi', return_value='a'*40), \
                patch.object(sources, 'debian_sources', return_value=['debian-fixture']), \
                patch.object(sources, 'rust_sources', return_value=['rust-fixture']), \
                patch.object(sources, 'runtime_sources', return_value={'runtime': 'fixture'}), \
                patch.object(sources.subprocess, 'run') as git:
            row = sources.collect(REPO, [], destination, notices, self.root/'evdi', self.root/'cache')
        self.assertEqual(row, dict(debian=['debian-fixture'], rust=['rust-fixture'], evdi_revision='a'*40,
                                   runtime={'runtime': 'fixture'}))
        self.assertIn('AppImage', (notices / 'index.html').read_text())
        self.assertEqual(json.loads((destination/'manifest.json').read_text()), row)
        self.assertEqual((destination/'manifest.json').read_bytes(), (notices/'manifest.json').read_bytes())
        self.assertIn('--output=' + str(destination/'libevdi-v1.15.0.tar.gz'), git.call_args.args[0])

    def t497_bundle(self):
        bundle = self.root/'bundle'
        for name in ['blent', 'blent-gui', 'blent-audio', 'blent-usb-broker', 'blent-usb-io', 'evdi_helper', 'libevdi.so.1.15.0']:
            self.write(bundle/'bin'/name, 'fixture binary')
        programs = [self.write(self.root/'pinned/bin'/name, 'fixture stock') for name in ['ffmpeg', 'ffprobe']]
        programs.append(self.write(self.root/'stock/adb', 'fixture stock'))
        return bundle, programs

    def test_t497_staging_keeps_stock_tools_unmodified_and_evdi_replaceable(self):
        bundle, stock = self.t497_bundle()
        target = self.root/'staged.AppDir'
        dependency = self.write(self.root/'libextra.so.1', 'fixture dependency')
        dependencies = {'libevdi.so.1': bundle/'bin/libevdi.so.1.15.0', 'libextra.so.1': dependency}
        with patch.object(build.shutil, 'which', side_effect=lambda name: str(self.root/'stock'/name)), \
                patch.object(ffmpeg_bundle, 'verify'), \
                patch.object(elf, 'verify_abi') as abi, patch.object(elf, 'closure', return_value=dependencies), \
                patch.object(elf, 'set_app_rpath') as rpath, patch.object(elf, 'check_loaded') as loaded:
            paths = build.stage(REPO, bundle, target, self.root/'pinned')
        self.assertEqual(paths, [Path('/bin/bash'), stock[-1], dependency])
        self.assertFalse((target/'usr/bin/blent-audio').exists())
        self.assertEqual(abi.call_count, 10)
        self.assertEqual(rpath.call_count, 6)
        self.assertEqual(loaded.call_count, 6)
        self.assertTrue((target/'usr/bin/libevdi.so.1').is_symlink())
        identity = target/'usr/bin/ffmpeg.blent-runtime.json'
        self.assertTrue(identity.is_file(), 'T1676 packaged launcher lacks native runtime identity')
        self.assertEqual(json.loads(identity.read_text()), {'schema': 1, 'files': ['libexec/ffmpeg']})
        self.assertNotIn('libevdi.so.1', dependencies)
        for program in stock:
            self.assertEqual((target/'usr/libexec'/program.name).read_bytes(), program.read_bytes())
            self.assertIn('LD_LIBRARY_PATH=', (target/'usr/bin'/program.name).read_text())
        with patch.object(build.shutil, 'which', return_value=None):
            self.assertEqual(build.stock_paths(self.root/'pinned'), [*stock[:2], Path('/nonexistent/adb')])

    def build_pair(self, package):
        args = SimpleNamespace(bundle=self.root/'bundle', output=self.root/'output', version='1.2.3',
                               evdi_source=self.root/'evdi', source_cache=self.root/'cache', tool_cache=self.root/'tools',
                               ffmpeg_prefix=self.root/'pinned')

        def collect(_repo, _paths, destination, *_args):
            destination.mkdir()
            (destination / 'LICENSE').write_text('new source')

        def invoke(command, **_kwargs):
            package(Path(command[-1]))

        with patch.object(build, 'stage', return_value=[]), patch.object(sources, 'collect', side_effect=collect), \
                patch.object(tools, 'prepare', return_value={'appimagetool': 'fixture'}), \
                patch.object(build.runtime_build, 'build', return_value=self.root/'runtime'), \
                patch.object(build.shutil, 'copytree'), patch.object(build.subprocess, 'run', side_effect=invoke):
            build.build(args)

    def prior_pair(self):
        image = self.write(self.root/'output/blent-1.2.3-x86_64.AppImage', 'old image')
        archive = self.write(self.root/'output/blent-1.2.3-AppImage-sources.tar.gz', 'old source')
        return image, archive

    def test_t2432_failure_cancellation_and_invalid_outputs_keep_prior_pair(self):
        image, archive = self.prior_pair()
        for failure in [subprocess.CalledProcessError(1, 'appimagetool'), KeyboardInterrupt(), None, b'', b'junk']:
            with self.subTest(failure=failure):
                def package(target):
                    if isinstance(failure, BaseException):
                        target.write_bytes(b'partial')
                        raise failure
                    if failure is not None:
                        target.write_bytes(failure)
                        target.chmod(0o755)
                with self.assertRaises((subprocess.CalledProcessError, KeyboardInterrupt, OSError, ValueError)):
                    self.build_pair(package)
                self.assertEqual(image.read_text(), 'old image')
                self.assertEqual(archive.read_text(), 'old source')

    def test_t2432_partial_publication_rolls_back_both_files_then_retries(self):
        image, archive = self.prior_pair()
        original = os.replace
        interrupted = False

        def cancel(source, target):
            nonlocal interrupted
            original(source, target)
            if Path(target) == archive and not interrupted:
                interrupted = True
                raise KeyboardInterrupt()

        def package(target):
            self.write(target, '\x7fELFnew image')

        with patch.object(os, 'replace', side_effect=cancel), self.assertRaises(KeyboardInterrupt):
            self.build_pair(package)
        self.assertTrue(interrupted)
        self.assertEqual(image.read_text(), 'old image')
        self.assertEqual(archive.read_text(), 'old source')
        self.build_pair(package)
        self.assertEqual(image.read_text(), '\x7fELFnew image')
        with tarfile.open(archive) as source:
            self.assertEqual(source.extractfile('sources/LICENSE').read(), b'new source')

    def test_t2432_interrupted_initial_publication_leaves_no_partial_pair(self):
        image = self.root / 'output/blent-1.2.3-x86_64.AppImage'
        archive = self.root / 'output/blent-1.2.3-AppImage-sources.tar.gz'
        original = os.replace

        def fail(source, target):
            if Path(target) == image:
                self.assertTrue(archive.exists())
                raise OSError('image publication failed')
            original(source, target)

        with patch.object(os, 'replace', side_effect=fail), self.assertRaisesRegex(OSError, 'image publication failed'):
            self.build_pair(lambda target: self.write(target, '\x7fELFnew image'))
        self.assertFalse(image.exists())
        self.assertFalse(archive.exists())

    def test_t2432_interrupted_rollback_is_recovered_before_the_next_build(self):
        image, archive = self.prior_pair()
        original_replace = os.replace
        original_link = os.link

        def publish(source, target):
            original_replace(source, target)
            if Path(target) == archive:
                raise KeyboardInterrupt()

        def restore(source, target, **kwargs):
            if Path(target) == image:
                raise OSError('rollback interrupted')
            original_link(source, target, **kwargs)

        with patch.object(os, 'replace', side_effect=publish), patch.object(os, 'link', side_effect=restore):
            with self.assertRaisesRegex(OSError, 'rollback interrupted'):
                self.build_pair(lambda target: self.write(target, '\x7fELFnew image'))

        def after_recovery(_target):
            self.assertEqual(image.read_text(), 'old image')
            self.assertEqual(archive.read_text(), 'old source')
            raise KeyboardInterrupt()

        with self.assertRaises(KeyboardInterrupt):
            self.build_pair(after_recovery)
        self.assertEqual(image.read_text(), 'old image')
        self.assertEqual(archive.read_text(), 'old source')

    def test_t2432_competing_builder_cannot_reset_an_owned_workspace(self):
        self.prior_pair()

        def first(target):
            with self.assertRaises(BlockingIOError):
                self.build_pair(lambda _path: self.fail('second builder entered'))
            self.write(target, '\x7fELFnew image')

        self.build_pair(first)

    def test_t2432_killed_publisher_recovers_prior_pair_and_reclaims_staging(self):
        import signal
        image, archive = self.prior_pair()
        child = """
import os, signal, sys
from pathlib import Path
from unittest.mock import patch
from test_appimage import AppImageTest
fixture = AppImageTest()
fixture.root = Path(sys.argv[1])
replace = os.replace
def publish(source, target):
    replace(source, target)
    if Path(target) == Path(sys.argv[2]):
        (fixture.root / 'abandoned').write_text(str(Path(source).parent))
        os.kill(os.getpid(), signal.SIGKILL)
with patch.object(os, 'replace', side_effect=publish):
    fixture.build_pair(lambda image: fixture.write(image, '\\x7fELFnew image'))
"""
        result = subprocess.run([sys.executable, '-c', child, self.root, archive], cwd=Path(__file__).parent)
        self.assertEqual(result.returncode, -signal.SIGKILL)
        abandoned = Path((self.root / 'abandoned').read_text())
        self.assertTrue(abandoned.is_dir())
        self.assertFalse(image.exists())

        def after_restart(_target):
            self.assertFalse(abandoned.exists(), 'abandoned staging tree survived retry')
            self.assertEqual(image.read_text(), 'old image')
            self.assertEqual(archive.read_text(), 'old source')
            raise KeyboardInterrupt()

        with self.assertRaises(KeyboardInterrupt):
            self.build_pair(after_restart)

    def test_t2432_truncated_archive_and_invalid_image_preserve_prior_pair(self):
        image, archive = self.prior_pair()

        def truncated(target):
            self.write(target, '\x7fELFnew image')
            source = target.parent / archive.name
            source.write_bytes(source.read_bytes()[:-4])

        with self.assertRaises((ValueError, EOFError, OSError, tarfile.TarError)):
            self.build_pair(truncated)
        with self.assertRaises(ValueError):
            self.build_pair(lambda target: target.write_bytes(b'\x7fELFnew image'))
        with patch.object(tarfile.TarFile, 'add'), self.assertRaises(ValueError):
            self.build_pair(lambda target: self.write(target, '\x7fELFnew image'))
        self.assertEqual(image.read_text(), 'old image')
        self.assertEqual(archive.read_text(), 'old source')
        image.unlink()
        image.symlink_to(archive)
        with self.assertRaises(ValueError):
            self.build_pair(lambda target: self.write(target, '\x7fELFnew image'))
        self.assertTrue(image.is_symlink())
        self.assertEqual(archive.read_text(), 'old source')

    def test_t497_build_replaces_stale_assets_and_archives_corresponding_sources(self):
        args = SimpleNamespace(bundle=self.root/'bundle', output=self.root/'output', version='1.2.3',
                               evdi_source=self.root/'evdi', source_cache=self.root/'cache', tool_cache=self.root/'tools',
                               ffmpeg_prefix=self.root/'pinned', ffmpeg_cache=self.root/'ffmpeg-cache', ffmpeg_jobs=2)
        self.write(args.output/'appimage-work/stale', 'stale')
        image = args.output/'blent-1.2.3-x86_64.AppImage'
        self.write(image, 'old image')
        tool = self.write(self.root/'appimagetool', '#!/bin/sh\nfor last do :; done\nprintf "\\177ELFimage" > "$last"\nchmod +x "$last"\nprintf "%s\\n" "$@" > "$0.args"\n')
        def collect(_repo, _paths, destination, _notices, _evdi, _cache, prefix):
            self.assertEqual(prefix, self.root/'pinned')
            destination.mkdir(parents=True)
            (destination/'LICENSE').write_text('source fixture')
        with patch.object(build, 'stage', return_value=[]), patch.object(sources, 'collect', side_effect=collect), \
                patch.object(tools, 'prepare', return_value={'appimagetool': tool}), \
                patch.object(build.runtime_build, 'build', return_value=self.root/'runtime') as runtime, \
                patch.object(build.runtime_build, 'bundle_depth') as depth, \
                patch.object(build.shutil, 'copytree') as recipe:
            build.build(args)
        runtime.assert_called_once_with(args.output/'appimage-work/sources', args.output/'appimage-work/runtime-build')
        recipe.assert_called_once_with(args.output/'appimage-work/runtime-build/blent-runtime-build', args.output/'appimage-work/sources/blent-runtime-build')
        depth.assert_called_once_with(args.output/'appimage-work/Blent.AppDir')
        self.assertFalse((args.output/'appimage-work/stale').exists())
        self.assertEqual(image.read_text(), '\x7fELFimage')
        with tarfile.open(args.output/'blent-1.2.3-AppImage-sources.tar.gz') as archive:
            self.assertEqual(archive.extractfile('sources/LICENSE').read(), b'source fixture')
        self.assertIn('--runtime-file\n' + str(self.root/'runtime'), tool.with_suffix('.args').read_text())


if __name__ == '__main__':
    unittest.main()
