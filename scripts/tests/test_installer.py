"""Installer refactors retain distro commands without changing the machine."""
from pathlib import Path
import mmap
import subprocess
import tempfile
import unittest
from shell_fixture import run as run_shell

REPO = Path(__file__).resolve().parents[2]
SOURCE = (REPO / 'scripts/install.sh').read_text().removesuffix('main "$@"\n')
PROGRAMS = ['blent', 'blent-gui', 'blent-usb-broker', 'blent-usb-io', 'evdi_helper']

DEPENDENCY_STUBS = r'''
PROJECT_DIR=$1
MOCK_SYSTEM=$2
sudo() {
    if [[ ${REFUSE_EVDI:-0} == 1 && $* == *libevdi* ]]; then return 1; fi
    printf 'installed: %s\n' "$*"
}
pkg-config() { return 0; }
LIBCLANG_PATH="$MOCK_SYSTEM/fixture-clang"
touch "$LIBCLANG_PATH"
ffmpeg() { :; }
adb() { :; }
ls() { return 1; }
[() {
    if [[ $1 == -f && ( $2 == /usr/* || $2 == /lib/* || $2 == /lib64/* ) ]]; then
        builtin [ -f "$MOCK_SYSTEM$2" ]
    else builtin [ "$@"; fi
}
'''


class InstallerTest(unittest.TestCase):
    def test_t231_other_init_systems_receive_boot_module_guidance(self):
        from test_system_setup import SystemSetupTest
        with tempfile.TemporaryDirectory() as directory:
            result = SystemSetupTest().exercise(Path(directory))
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIn('Configure your init system to load evdi and uinput at boot', result.stderr)
            self.assertIn('modules-load.d support is not guaranteed', result.stderr)

    def distribution_fixture(self, distro):
        stubs = r'''
sudo() { printf 'packages: %s\n' "$*"; }
pacman() { return 1; }
yay() { printf 'packages: yay %s\n' "$*"; }
paru() { printf 'packages: paru %s\n' "$*"; }
install_distro_deps "$1"
'''
        result = run_shell(SOURCE + stubs, [distro], cwd=REPO,
                           capture_output=True, text=True)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        return result.stdout

    def test_t230_retired_families_require_manual_dependencies(self):
        for distro in ['fedora', 'rhel', 'centos', 'rocky', 'almalinux', 'opensuse']:
            with self.subTest(distro=distro):
                output = self.distribution_fixture(distro)
                self.assertIn('Unknown distro. Install manually:', output)
                self.assertNotIn('packages:', output)

    def test_t230_mixed_retired_families_do_not_install_packages(self):
        for distro in ['centos rhel fedora', 'rocky rhel centos fedora', 'almalinux rhel centos fedora']:
            with self.subTest(distro=distro):
                output = self.distribution_fixture(distro)
                self.assertIn('Unknown distro. Install manually:', output)
                self.assertNotIn('packages:', output)

    def test_t230_unknown_ids_do_not_match_substrings_of_supported_families(self):
        for distro in ['unknown', 'notfedora', 'pinearch', 'notubuntu', 'notsuse']:
            with self.subTest(distro=distro):
                output = self.distribution_fixture(distro)
                self.assertIn('Unknown distro. Install manually:', output)
                self.assertNotIn('packages:', output)

    def dependency_fixture(self, root, prebuilt, library):
        project, system = root / 'project', root / 'system'
        project.mkdir()
        system.mkdir()
        if prebuilt:
            (project / 'bin').mkdir()
            (project / 'bin/blent').write_text('fixture')
        if library:
            base = project if library.startswith('bin/') else system
            path = base / library
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text('fixture library')
        return project, system

    def dependency_output(self, fixture, commands):
        result = run_shell(SOURCE + DEPENDENCY_STUBS + commands, fixture,
                           cwd=REPO, capture_output=True, text=True)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        return result.stdout

    def test_t2834_default_dependencies_exclude_audio(self):
        with tempfile.TemporaryDirectory() as temp:
            fixture = self.dependency_fixture(Path(temp), False, None)
            output = self.dependency_output(fixture, """
pacman() { return 0; }
install_arch_deps
install_debian_deps
pkg-config() { [[ $* == '--exists libusb-1.0 libdrm' ]]; }
has_libclang() { return 1; }
check_source_deps
""")
            self.assertNotRegex(output, 'pipewire|libspa|clang')

    def test_t2354_arch_build_packages_only_for_source(self):
        packages = {'clang', 'pipewire', 'libdrm', 'pkgconf', 'gcc', 'make', 'python'}
        for prebuilt in [False, True]:
            with self.subTest(prebuilt=prebuilt), tempfile.TemporaryDirectory() as temp:
                fixture = self.dependency_fixture(Path(temp), prebuilt, None)
                output = self.dependency_output(fixture, 'enable_audio_build; pacman() { return 0; }; install_arch_deps')
                self.assertEqual(packages.intersection(output.split()), set() if prebuilt else packages)

    def test_t2029_native_build_packages_only_for_source(self):
        packages = {'libusb-1.0-0-dev', 'libpipewire-0.3-dev', 'libspa-0.2-dev', 'libclang-dev'}
        for prebuilt in [False, True]:
            with self.subTest(prebuilt=prebuilt), tempfile.TemporaryDirectory() as temp:
                fixture = self.dependency_fixture(Path(temp), prebuilt, None)
                output = self.dependency_output(fixture, 'enable_audio_build; install_debian_deps')
                self.assertEqual(packages.intersection(output.split()), set() if prebuilt else packages)

    def test_t2029_preflight_reports_missing_source_dependencies(self):
        commands = """
enable_audio_build
pkg-config() { [[ $* == '--exists libusb-1.0 libdrm libpipewire-0.3 libspa-0.2' ]] && [[ $HEADERS == yes ]]; }
LIBCLANG_PATH="$MOCK_SYSTEM/clang"
mkdir "$LIBCLANG_PATH"
HEADERS=no
check_deps || :
HEADERS=yes
check_deps || :
touch "$LIBCLANG_PATH/libclang.so"
HEADERS=no
check_deps || :
HEADERS=yes
check_deps
"""
        for prebuilt in [False, True]:
            with self.subTest(prebuilt=prebuilt), tempfile.TemporaryDirectory() as temp:
                library = 'bin/libevdi.so.1' if prebuilt else 'usr/local/lib/libevdi.so'
                fixture = self.dependency_fixture(Path(temp), prebuilt, library)
                output = self.dependency_output(fixture, commands)
                self.assertEqual(output.count('Dependencies look complete'), 4 if prebuilt else 1)
                self.assertEqual('libclang is missing' in output, not prebuilt)
                self.assertEqual('development packages are missing' in output, not prebuilt)

    def test_t229_missing_evdi_packages_do_not_block_runtime_tools(self):
        for prebuilt in [True, False]:
            with self.subTest(prebuilt=prebuilt), tempfile.TemporaryDirectory() as temp:
                fixture = self.dependency_fixture(Path(temp), prebuilt, None)
                output = self.dependency_output(fixture, 'REFUSE_EVDI=1\ninstall_debian_deps\n')
                installed = [line.split() for line in output.splitlines() if line.startswith('installed:')]
                self.assertTrue(any('ffmpeg' in args and 'adb' in args for args in installed),
                                'T229: missing libevdi prevented runtime tools installation')
                self.assertTrue(any('evdi-dkms' in args for args in installed))

    def test_t229_library_requirements_follow_bundle_or_source(self):
        cases = [
            (True, 'bin/libevdi.so.1', None, True),
            (True, 'usr/local/lib/libevdi.so.1', None, True),
            (True, None, 'libevdi1', False),
            (False, 'usr/local/lib/libevdi.so', None, True),
            (False, 'usr/local/lib/libevdi.so.1', 'libevdi-dev', False),
            (False, 'bin/libevdi.so.1', 'libevdi-dev', False),
            (False, None, 'libevdi-dev', False),
        ]
        for prebuilt, library, package, complete in cases:
            with self.subTest(prebuilt=prebuilt, library=library), tempfile.TemporaryDirectory() as temp:
                fixture = self.dependency_fixture(Path(temp), prebuilt, library)
                output = self.dependency_output(fixture, 'install_debian_deps\ncheck_deps\n')
                packages = [part for line in output.splitlines() if line.startswith('installed:')
                            for part in line.split() if part.startswith('libevdi')]
                self.assertEqual(packages, [] if package is None else [package],
                                 'T229: source and runtime library requirements were mixed')
                self.assertEqual('Dependencies look complete' in output, complete,
                                 'T229: library availability did not match the build/load route')

    def test_t345_installed_binaries_are_executable(self):
        with tempfile.TemporaryDirectory(prefix='blent-executable-install-') as tmp:
            source, installed = self.upgrade_fixture(Path(tmp))
            for name in ['blent', 'blent-gui', 'blent-usb-broker', 'blent-usb-io', 'evdi_helper']:
                (source / name).chmod(0o644)
            result = self.install_fixture(source, installed)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            for name in ['blent', 'evdi_helper', 'blent-gui']:
                with self.subTest(binary=name):
                    launched = subprocess.run([str(installed / name)], capture_output=True, text=True)
                    self.assertEqual(launched.returncode, 0, launched.stdout + launched.stderr)

    def test_t249_upgrade_preserves_a_running_library_mapping(self):
        with tempfile.TemporaryDirectory(prefix='blent-upgrade-') as tmp:
            root = Path(tmp)
            project = root / 'release'
            source = project / 'bin'
            installed = root / 'installed bin'
            source.mkdir(parents=True)
            installed.mkdir()
            for name in PROGRAMS:
                (source / name).write_text('#!/bin/sh\nexit 0\n')
            library = 'libevdi.so.1.15.0'
            (source / library).write_bytes(b'N' * 4096)
            (installed / library).write_bytes(b'O' * 4096)
            (source / 'libevdi.so.1').symlink_to(library)
            (installed / 'libevdi.so.1').symlink_to(library)
            with (installed / library).open('rb') as old:
                with mmap.mmap(old.fileno(), 0, access=mmap.ACCESS_READ) as active:
                    result = run_shell(SOURCE + '\nPROJECT_DIR=$1\nBIN_DIR=$2\ninstall_binaries\n',
                                       [project, installed], cwd=REPO, capture_output=True, text=True)
                    self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                    self.assertTrue(active[:] == b'O' * 4096,
                                    'T249: upgrade modified a running helper library mapping')
            self.assertEqual((installed / library).read_bytes(), b'N' * 4096)
            self.assertTrue((installed / 'libevdi.so.1').is_symlink())
            self.assertEqual((installed / 'libevdi.so.1').resolve(), installed / library)

    def test_t261_failed_upgrade_preserves_installed_executables(self):
        for failure in ['missing-helper', 'failed-copy']:
            with self.subTest(failure=failure), tempfile.TemporaryDirectory(prefix='blent-upgrade-') as tmp:
                source, installed = self.upgrade_fixture(Path(tmp))
                if failure == 'missing-helper':
                    (source / 'evdi_helper').unlink()
                stub = 'cp() { case "$1" in */blent-gui) return 77 ;; *) command cp "$@" ;; esac; }\n' if failure == 'failed-copy' else ''
                result = self.install_fixture(source, installed, stub)
                self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
                for name in ['blent', 'blent-gui', 'blent-usb-broker', 'blent-usb-io', 'evdi_helper']:
                    self.assertEqual((installed / name).read_text(), 'old-' + name,
                                     'T261: failed staging replaced an installed executable')
                self.assertEqual(list(installed.glob('.blent-*')), [])

    def test_t1928_omitted_program_keeps_installation_and_launcher(self):
        """T1928: every bundle builds the GUI, so a missing program aborts publication."""
        for omitted in ['blent-gui', 'blent-usb-broker']:
            for upgrade in [False, True]:
                with self.subTest(omitted=omitted, upgrade=upgrade), \
                        tempfile.TemporaryDirectory(prefix='blent-upgrade-') as tmp:
                    root = Path(tmp)
                    source, installed = self.upgrade_fixture(root)
                    applications = root / 'applications'
                    applications.mkdir()
                    if upgrade:
                        (applications / 'blent.desktop').write_text('old launcher\n')
                    else:
                        for entry in installed.iterdir():
                            entry.unlink()
                    (source / omitted).unlink()
                    result = run_shell(SOURCE + '\nPROJECT_DIR=$1\nSCRIPT_DIR=$2\nAPP_DIR=$3\nBIN_DIR=$4\n'
                                       'install_icons() { :; }\ninstall_user_service() { :; }\n'
                                       'install_files no-enable\n',
                                       [source.parent, REPO / 'scripts', applications, installed],
                                       cwd=REPO, capture_output=True, text=True)
                    self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
                    self.assertNotIn('Desktop entry installed', result.stdout)
                    launchers = sorted(p.name for p in applications.iterdir())
                    self.assertEqual(launchers, ['blent.desktop'] if upgrade else [],
                                     'T1928: launcher published for an unavailable GUI')
                    if upgrade:
                        self.assertEqual((applications / 'blent.desktop').read_text(), 'old launcher\n')
                    expected = {name: 'old-' + name for name in PROGRAMS} if upgrade else {}
                    self.assertEqual({p.name: p.read_text() for p in installed.iterdir()}, expected,
                                     'T1928: an incomplete program set was published')

    def upgrade_fixture(self, root):
        source = root / 'release' / 'bin'
        installed = root / 'installed bin'
        source.mkdir(parents=True)
        installed.mkdir()
        for name in PROGRAMS:
            (source / name).write_text('#!/bin/sh\nexit 0\n')
            (installed / name).write_text('old-' + name)
        return source, installed

    def install_fixture(self, source, installed, stub=''):
        return run_shell(SOURCE + '\nPROJECT_DIR=$1\nBIN_DIR=$2\n' + stub + 'install_binaries\n',
                         [source.parent, installed], cwd=REPO, capture_output=True, text=True)

    def run_installer(self, commands):
        result = run_shell(SOURCE + commands, capture_output=True, text=True, cwd=REPO)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        return result.stdout

    def test_t316_tarball_installs_gui_x11_runtime_libraries(self):
        # These libraries are loaded by winit/xkbcommon at runtime; ldd misses
        # them. T314's isolated GUI launch demonstrates the resulting failure.
        debian = ['libx11-6', 'libx11-xcb1', 'libxcursor1', 'libxi6', 'libxkbcommon-x11-0']
        cases = [
            ('debian', '', debian),
            ('debian', 'FAIL_DEBIAN=1\n', debian),
            ('arch', '', ['libx11', 'libxcursor', 'libxi', 'libxkbcommon-x11']),
        ]
        stubs = r'''
sudo() {
    if [[ ${FAIL_DEBIAN:-0} == 1 && ( $* == *libevdi-dev* || $* == *'ffmpeg adb '* ) ]]; then return 1; fi
    printf 'packages: %s\n' "$*"
}
pacman() { return 1; }
yay() { :; }
'''
        for distro, scenario, packages in cases:
            with self.subTest(distro=distro, scenario=scenario):
                output = self.run_installer(stubs + scenario + f'install_distro_deps "{distro}"\n')
                installed = [line.split() for line in output.splitlines() if line.startswith('packages:')]
                for package in packages:
                    self.assertTrue(any(package in command for command in installed),
                                    f'T316: {package} missing from successful installation commands: {output}')

    def test_t214_distro_dependencies_keep_commands_and_fallbacks(self):
        stubs = '''
sudo() { printf 'sudo %s\\n' "$*"; }
pacman() { return 1; }
yay() { printf 'yay %s\\n' "$*"; }
has_evdi_library() { return 1; }
'''
        families = {
            'ubuntu debian': ['apt-get update', 'ffmpeg adb', 'apt-get install -y libevdi-dev', 'evdi-dkms'],
            'cachyos arch': ['pacman -S --needed --noconfirm ffmpeg android-tools', 'yay -S --needed --noconfirm evdi-dkms'],
            'unknown': ['Unknown distro. Install manually:'],
        }
        for distro, expected in families.items():
            with self.subTest(distro=distro):
                output = self.run_installer(stubs + f'install_distro_deps "{distro}"\n')
                for command in expected:
                    self.assertIn(command, output)

    def test_t214_debian_fallback_keeps_kernel_install_independent(self):
        output = self.run_installer('''
sudo() {
    printf 'sudo %s\\n' "$*"
    case "$*" in *'ffmpeg adb '*|*libevdi-dev*) return 1 ;; esac
}
has_evdi_library() { return 1; }
install_debian_deps
''')
        self.assertIn('ffmpeg android-tools-adb', output)
        self.assertIn('apt-get install -y libevdi-dev', output)
        self.assertIn('apt-get install -y evdi-dkms', output)

    def test_t216_system_setup_keeps_boot_configuration_and_live_fallback(self):
        from test_system_setup import SystemSetupTest
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            result = SystemSetupTest().exercise(root)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIn('options evdi initial_device_count=1 initial_loglevel=3\n', (root/'etc/modprobe.d/blent-evdi.conf').read_text())
            self.assertEqual((root/'etc/modules-load.d/blent.conf').read_text(), 'evdi\nuinput\n')
            for expected in ['modprobe uinput', 'gpu-boot-order.sh', 'setup-evdi.sh']:
                self.assertIn(expected, (root/'calls').read_text())


class InstallerPublicationTest(unittest.TestCase):
    def test_t2801_rollback_removes_only_newly_published_binary(self):
        with tempfile.TemporaryDirectory() as directory:
            fixture = InstallerTest()
            source, installed = fixture.upgrade_fixture(Path(directory))
            (installed / 'blent').unlink()
            stub = """
mv() {
    if [[ $3 == */next/blent-gui ]]; then return 7; fi
    command mv "$@"
}
"""
            failed = fixture.install_fixture(source, installed, stub)
            self.assertNotEqual(failed.returncode, 0)
            self.assertEqual(set(installed.iterdir()), {installed / n for n in PROGRAMS if n != 'blent'})
            for name in PROGRAMS[1:]:
                self.assertEqual((installed / name).read_text(), 'old-' + name)

    def test_t1946_late_collision_keeps_complete_previous_binary_set(self):
        self.exercise_publication(collision=True)

    def test_t1946_rename_failure_rolls_back_the_published_prefix(self):
        self.exercise_publication(collision=False)

    def exercise_publication(self, collision):
        fail_last_rename = """
mv() {
    if [[ $3 == */next/blent-usb-io ]]; then return 1; fi
    command mv "$@"
}
"""

        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / 'bin'
            destination = root / 'installed'
            source.mkdir()
            destination.mkdir()
            names = ('blent', 'blent-gui', 'blent-usb-broker',
                     'blent-usb-io', 'evdi_helper')
            for name in names:
                (source / name).write_text('new ' + name)
                (destination / name).write_text('old ' + name)
            script = SOURCE + '\nPROJECT_DIR=$1\nBIN_DIR=$2\n'
            if collision:
                (destination / 'blent-usb-io').unlink()
                (destination / 'blent-usb-io').mkdir()
            else:
                script += fail_last_rename
            result = run_shell(script + 'install_binaries\n', [root, destination], cwd=REPO,
                               capture_output=True, text=True)
            self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
            for name in names:
                if not collision or name != 'blent-usb-io':
                    self.assertEqual((destination / name).read_text(), 'old ' + name)
            self.assertEqual(list(destination.glob('.blent-install*')), [])
            if collision:
                (destination / 'blent-usb-io').rmdir()
            result = run_shell(SOURCE + '\nPROJECT_DIR=$1\nBIN_DIR=$2\ninstall_binaries\n',
                               [root, destination], cwd=REPO, capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            for name in names:
                self.assertEqual((destination / name).read_text(), 'new ' + name)

    def test_t1946_failed_rollback_retains_previous_files_and_excludes_reinstall(self):
        with tempfile.TemporaryDirectory() as directory:
            source, installed = InstallerTest().upgrade_fixture(Path(directory))
            stub = """
mv() {
    case "$3" in
        */next/blent-usb-io|*/previous/blent) return 1 ;;
    esac
    command mv "$@"
}
"""
            first = InstallerTest().install_fixture(source, installed, stub)
            self.assertNotEqual(first.returncode, 0)
            self.assertIn('Binary rollback incomplete', first.stdout)
            backup = installed / '.blent-install.in-progress/previous/blent'
            self.assertEqual(backup.read_text(), 'old-blent')
            second = InstallerTest().install_fixture(source, installed)
            self.assertNotEqual(second.returncode, 0)
            self.assertIn('unresolved rollback', second.stdout)
            self.assertEqual(backup.read_text(), 'old-blent')


if __name__ == '__main__':
    unittest.main()
