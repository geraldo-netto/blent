"""T269: every setup entry point preserves live EVDI devices (no kernel access)."""
from pathlib import Path
import json
import os
import subprocess
import tempfile
import unittest
from shell_fixture import run as run_shell

REPO = Path(__file__).resolve().parents[2]

MOCK = r'''#!/usr/bin/env python3
from pathlib import Path
import json, os, sys
root = Path(os.environ['BLENT_SETUP_FIXTURE'])
name, args = Path(sys.argv[0]).name, sys.argv[1:]
args = [arg.replace(str(root / 'evdi') + '/', '/sys/devices/evdi/') for arg in args]
with (root / 'commands').open('a') as log:
    log.write(json.dumps([name] + args) + '\n')
count = root / 'count'
if name == 'sudo':
    os.execvp(args[0], args)
elif name == 'lsmod':
    if count.exists(): print('evdi 123 2')  # Active consumers, not just loaded.
elif name == 'cat' and args == ['/sys/devices/evdi/count']:
    if not count.exists(): sys.exit(1)
    print(count.read_text())
elif name == 'loginctl':
    if args[0] == 'list-seats':
        print('seat0\nseat1')
    elif args[0] == 'show-seat':
        if args[1] == 'seat1':
            print('invalid/session')
            sys.exit(0)
        print('2')
    else:
        print('Type=wayland\nDesktop=KDE\nActive=yes\nSeat=seat0')
elif name == 'pgrep':
    if os.environ.get('XWAYLAND_PRESENT'):
        import re
        sys.exit(0 if re.fullmatch(args[-1], 'Xwayland') else 1)
    if os.environ.get('XORG_AFTER_LOAD') and (root / 'loaded').exists(): sys.exit(0)
    if os.environ.get('XORG_QUERY_FAIL'): sys.exit(2)
    sys.exit(0 if os.environ.get('XORG_PRESENT') else 1)
elif name == 'modprobe':
    if args == ['evdi']: (root / 'loaded').touch()
    if args == ['evdi'] and not count.exists():
        if os.environ.get('FAIL_LOAD'): sys.exit(1)
        count.write_text('0')
elif name == 'tee' and args == ['/sys/devices/evdi/add']:
    value = sys.stdin.read().strip()
    if os.environ.get('FAIL_ADD'): sys.exit(1)
    if os.environ.get('INVALID_AFTER_ADD'): count.write_text('invalid')
    elif not os.environ.get('IGNORE_ADD'): count.write_text(str(int(count.read_text()) + int(value)))
elif name not in ['touch', 'udevadm', 'gtk-update-icon-cache', 'pgrep', 'loginctl']:
    raise RuntimeError('Unexpected fixture command: ' + repr([name] + args))
'''


def setup_program(entry):
    if entry in ('script', 'two_devices'):
        args = ['2'] if entry == 'two_devices' else []
        return (REPO / 'scripts/setup-evdi.sh').read_text(), args
    if entry == 'system_setup':
        return ('source "$1/setup-system.sh"\nsetup_system "$BLENT_SETUP_FIXTURE/etc" "$2/packaging" "$1" "$BLENT_SETUP_FIXTURE/drm" "$BLENT_SETUP_FIXTURE/init"\n', [str(REPO/'scripts'),str(REPO)])
    if entry == 'installer':
        source = (REPO / 'scripts/install.sh').read_text().removesuffix('main "$@"\n')
        return source + '\nSCRIPT_DIR=$1\nPROJECT_DIR=$2\nsystem_setup\n', [str(REPO/'scripts'),str(REPO)]
    source = (REPO / 'packaging/arch/blent.install').read_text()
    return source + '\n' + entry + '\n', []


class EvdiSetupTest(unittest.TestCase):
    def run_setup(self, entry, count, failure=''):
        with tempfile.TemporaryDirectory(prefix='blent-evdi-setup-') as tmp:
            root = Path(tmp)
            (root / 'bin').mkdir()
            (root / 'evdi').mkdir()
            if count is not None:
                (root / 'count').write_text(str(count))
            for name in ['sudo', 'lsmod', 'modprobe', 'cat', 'tee', 'touch',
                         'udevadm', 'gtk-update-icon-cache', 'pgrep', 'loginctl']:
                program = root / 'bin' / name
                program.write_text(MOCK)
                program.chmod(0o755)
            source, args = setup_program(entry)
            if entry in ('script', 'two_devices'):
                args = [args[0] if args else '1', str(root / 'evdi')]
            # Map the installed, architecture-independent script into the source fixture.
            from system_setup_fixture import SOURCE
            source = SOURCE + '''sudo() { "$@"; }
bash() {
    case "$1" in
        */setup-system.sh) if [[ $2 == --activate-packaged ]]; then
            activate_packaged_system "$BLENT_SETUP_SCRIPTS"
            return
        fi
        setup_system "$BLENT_SETUP_FIXTURE/etc" "$BLENT_SETUP_RESOURCES" "$BLENT_SETUP_SCRIPTS" "$BLENT_SETUP_FIXTURE/drm" "$BLENT_SETUP_FIXTURE/init" ;;
        */setup-evdi.sh) command bash "$1" "${2:-}" "$BLENT_SETUP_FIXTURE/evdi" ;;
        *) command bash "$@" ;;
    esac
}
''' + source
            env = dict(os.environ, PATH=f'{root}/bin:{os.environ["PATH"]}', BLENT_SETUP_FIXTURE=tmp,
                       BLENT_SETUP_SCRIPT=str(REPO / 'scripts/setup-evdi.sh'),
                       BLENT_SETUP_RESOURCES=str(REPO/'packaging'), BLENT_SETUP_SCRIPTS=str(REPO/'scripts'),
                       BLENT_GPU_SCRIPT=str(REPO / 'scripts/gpu-boot-order.sh'))
            if failure:
                env[failure] = '1'
            result = run_shell(source, args, env=env, cwd=REPO, capture_output=True, text=True, timeout=5)
            trace = [json.loads(row) for row in (root / 'commands').read_text().splitlines()]
            final = (root / 'count').read_text() if (root / 'count').exists() else None
            return result, trace, final

    def test_t2750_xwayland_defers_only_missing_capacity(self):
        result, trace, final = self.run_setup('two_devices', 1, 'XWAYLAND_PRESENT')
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(final, '1')
        self.assertNotIn(['modprobe', 'evdi'], trace)
        self.assertIn('initial_device_count=2', result.stderr + result.stdout)
        self.assertIn('seat0 active session 2', result.stderr)
        self.assertIn('Type=wayland', result.stderr)
        self.assertIn('Desktop=KDE', result.stderr)
        self.assertIn('active seat unavailable', result.stderr)
        self.assertNotIn('invalid/session', result.stderr)
        ready, _, final = self.run_setup('two_devices', 2, 'XWAYLAND_PRESENT')
        self.assertEqual((ready.returncode, final), (0, '2'))

    def test_t2356_overlapping_add_requests_do_not_double_capacity(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / 'count').write_text('1')
            # Pause the kernel-facing add long enough for a second setup to inspect count.
            for name, body in [('pgrep', 'exit 1'), ('modprobe', 'exit 0'), ('tee', """
read -r delta
touch "$FIXTURE/adding"
sleep 0.3
flock "$FIXTURE/count" sh -c 'echo $(($(cat "$1") + $2)) > "$1"' sh "$FIXTURE/count" "$delta"
""")]:
                command = root / name
                command.write_text('#!/bin/sh\n' + body)
                command.chmod(0o755)
            env = dict(os.environ, PATH=str(root) + ':' + os.environ['PATH'], FIXTURE=str(root))
            args = ['sh', str(REPO / 'scripts/setup-evdi.sh'), '3', str(root)]
            with subprocess.Popen(args, env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE) as first:
                import time
                while not (root / 'adding').exists() and first.poll() is None:
                    time.sleep(0.005)
                second = subprocess.run(args, env=env, capture_output=True)
                first.communicate()
                self.assertEqual((first.returncode, second.returncode), (0, 0), second.stderr)
            self.assertEqual((root / 'count').read_text().strip(), '3')

    def test_t2750_xwayland_defers_absent_module(self):
        result, trace, final = self.run_setup('two_devices', None, 'XWAYLAND_PRESENT')
        self.assertNotEqual(result.returncode, 0)
        self.assertIsNone(final)
        self.assertNotIn(['modprobe', 'evdi'], trace)
        self.assertIn('initial_device_count=2', result.stderr + result.stdout)
        self.assertIn('seat0 active session 2', result.stderr)
        self.assertIn('Type=wayland', result.stderr)
        self.assertIn('Desktop=KDE', result.stderr)
        self.assertIn('active seat unavailable', result.stderr)
        self.assertNotIn('invalid/session', result.stderr)
        ready, _, final = self.run_setup('two_devices', 2, 'XWAYLAND_PRESENT')
        self.assertEqual((ready.returncode, final), (0, '2'))

    def test_t2356_new_xorg_session_prevents_locked_hot_add(self):
        result, trace, final = self.run_setup('two_devices', 1, 'XORG_AFTER_LOAD')
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(final, '1')
        self.assertNotIn(['tee', '/sys/devices/evdi/add'], trace)

    def test_t751_xorg_defers_module_loading_and_capacity_growth(self):
        for entry in ['script', 'installer', 'system_setup', 'post_install', 'post_upgrade']:
            for count in [None, 0]:
                with self.subTest(entry=entry, count=count):
                    result, trace, final = self.run_setup(entry, count, 'XORG_PRESENT')
                    self.assertNotIn(['modprobe', 'evdi'], trace, 'T751: Xorg must not gain a DRM driver')
                    self.assertNotIn(['tee', '/sys/devices/evdi/add'], trace, 'T751: Xorg must not gain a DRM card')
                    self.assertEqual(final, None if count is None else str(count))
                    self.assertIn('reboot', result.stdout + result.stderr)

    def test_t751_existing_capacity_needs_no_process_probe(self):
        for count in [1, 2, 3, 4]:
            result, trace, final = self.run_setup('script', count, 'XORG_QUERY_FAIL')
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertFalse(any(command[0] in ['pgrep', 'modprobe', 'tee'] for command in trace))
            self.assertEqual(final, str(count))

    def test_t751_failed_process_inventory_defers_device_mutation(self):
        for count in [None, 0, 1]:
            result, trace, final = self.run_setup('two_devices', count, 'XORG_QUERY_FAIL')
            self.assertNotEqual(result.returncode, 0)
            self.assertFalse(any(command[0] in ['modprobe', 'tee'] for command in trace))
            self.assertEqual(final, None if count is None else str(count))
            self.assertIn('reboot', result.stderr)

    def test_t269_install_and_upgrade_never_unload_and_add_only_missing_capacity(self):
        for entry in ['script', 'installer', 'system_setup', 'post_install', 'post_upgrade']:
            for count in [None, 0, 1, 2, 4]:
                with self.subTest(entry=entry, existing=count):
                    result, trace, final = self.run_setup(entry, count)
                    self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                    self.assertNotIn(['modprobe', '-r', 'evdi'], trace, 'T269: live device removed')
                    self.assertEqual(int(final), max(count or 0, 1), 'T269: required capacity missing')
                    if count is not None and count >= 1:
                        self.assertNotIn(['tee', '/sys/devices/evdi/add'], trace)

    def test_t2109_explicit_second_device_obeys_xorg_guard(self):
        for xorg, expected in [('', '2'), ('XORG_PRESENT', '1')]:
            with self.subTest(xorg=xorg):
                result, trace, final = self.run_setup('two_devices', 1, xorg)
                self.assertEqual(result.returncode == 0, not xorg)
                self.assertEqual(final, expected)
                self.assertEqual(['tee', '/sys/devices/evdi/add'] in trace, not xorg)

    def test_t269_setup_failure_defers_to_reboot_without_unloading(self):
        for entry in ['script', 'installer', 'system_setup', 'post_install', 'post_upgrade']:
            for count, failure in [(None, 'FAIL_LOAD'), (0, 'FAIL_ADD'), ('invalid', '')]:
                with self.subTest(entry=entry, existing=count, failure=failure):
                    result, trace, final = self.run_setup(entry, count, failure)
                    self.assertNotIn(['modprobe', '-r', 'evdi'], trace)
                    self.assertEqual(final, None if count is None else str(count))
                    self.assertIn('reboot', (result.stdout + result.stderr).lower())

    def test_t497_capacity_is_confirmed_after_a_successful_sysfs_write(self):
        for failure, final in [('INVALID_AFTER_ADD', 'invalid'), ('IGNORE_ADD', '0')]:
            with self.subTest(failure=failure):
                result, trace, actual = self.run_setup('script', 0, failure)
                self.assertNotEqual(result.returncode, 0)
                self.assertEqual(actual, final)
                self.assertIn(['tee', '/sys/devices/evdi/add'], trace)
                self.assertIn('reboot', result.stderr)

    def test_t2749_privileged_display_entry_rejects_paths_and_unbounded_counts(self):
        script = REPO / 'scripts/provision-display.sh'
        for args in [[], ['1', '/tmp'], ['0'], ['5'], ['-1'], [''], ['4 '], ['2147483648']]:
            self.assertEqual(subprocess.run(['/bin/sh', script, *args]).returncode, 2)

    def test_t497_invalid_capacity_never_runs_system_commands(self):
        for value in ['0', '5', '-1', '2.0', '4294967295', 'invalid']:
            with self.subTest(value=value):
                result = run_shell((REPO / 'scripts/setup-evdi.sh').read_text(), [value],
                                   env=dict(os.environ, PATH='/no/commands'), executable='/bin/bash',
                                   capture_output=True, text=True)
                self.assertEqual(result.returncode, 2)
                self.assertIn('Usage:', result.stderr)


class SetupDiscovery(unittest.TestCase):
    def test_t2806_setup_cases_are_individually_discovered(self):
        import ast
        tree = ast.parse(Path(__file__).read_text())
        for suite in (node for node in tree.body if isinstance(node, ast.ClassDef)):
            names = [entry.name for entry in suite.body
                     if isinstance(entry, ast.FunctionDef) and entry.name.startswith('test_')]
            self.assertEqual(len(names), len(set(names)), suite.name)


if __name__ == '__main__':
    unittest.main()
