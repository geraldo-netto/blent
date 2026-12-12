"""T1711: one setup policy, isolated files and native command boundaries."""
from pathlib import Path
import os
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]


class SystemSetupTest(unittest.TestCase):
    def test_t1711_every_route_uses_the_shared_setup(self):
        for path in ['Makefile', 'scripts/install.sh', 'packaging/arch/blent.install']:
            with self.subTest(route=path):
                self.assertIn('setup-system.sh', (ROOT / path).read_text())

    def exercise(self, root, fail='', evdi=0, gpu=0, mode='advisory'):
        program = ROOT / 'scripts/setup-system.sh'
        scripts = root / 'scripts'
        scripts.mkdir(exist_ok=True)
        for name, status in [('gpu-boot-order.sh', gpu), ('setup-evdi.sh', evdi)]:
            (scripts / name).write_text('#!/bin/sh\nprintf "%s\\n" ' + name + ' >> "$SETUP_LOG"\nexit ' + str(status) + '\n')
        source = '''source "$1"
modprobe() {
    if [[ $1 == -c ]]; then command modprobe -C "$SETUP_CONFIG" -c; return; fi
    printf 'modprobe %s\\n' "$*" >> "$SETUP_LOG"; [[ $SETUP_FAIL != module ]]; }
udevadm() { printf 'udevadm %s\\n' "$*" >> "$SETUP_LOG"; [[ $SETUP_FAIL != udev ]]; }
setup_system "$2/etc" "$3/packaging" "$2/scripts" "$2/drm" "$2/init" 2 "$4"
'''
        result = subprocess.run(['bash', '-eu', '-c', source, 'fixture', str(program), str(root), str(ROOT), mode],
            env=dict(os.environ, SETUP_LOG=str(root/'calls'), SETUP_CONFIG=str(root/'etc/modprobe.d'), SETUP_FAIL=fail),capture_output=True,text=True)
        return result

    def test_t2256_arch_activation_preserves_overrides_and_uses_vendor_defaults(self):
        from system_setup_fixture import SOURCE
        for override, capacity in [(None, '2'), ('4', '4'), ('invalid', 'unknown')]:
            with self.subTest(override=override), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                vendor = root / 'usr/lib/modprobe.d/blent-evdi.conf'
                vendor.parent.mkdir(parents=True)
                vendor.write_text('options evdi initial_device_count=2\n')
                local = root / 'etc/modprobe.d/blent-evdi.conf'
                if override is not None:
                    local.parent.mkdir(parents=True)
                    local.write_text(f'options evdi initial_device_count={override}\n')
                script = SOURCE + """
activate_uinput() { echo uinput-activated; }
activate_evdi() { echo evdi-activated; }
local_dir="$1/etc/modprobe.d"; vendor_dir="$1/usr/lib/modprobe.d"
modprobe() { command modprobe -C "$local_dir" -C "$vendor_dir" "$@"; }
activate_packaged_system "$1/scripts"
"""
                result = subprocess.run(['bash', '-eu', '-c', script, 'test', str(root)],
                                        capture_output=True, text=True)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertIn('uinput-activated', result.stdout)
                self.assertIn('evdi-activated', result.stdout)
                self.assertIn(f'uinput=ok evdi=ready boot-capacity={capacity}', result.stdout)
                self.assertFalse((root / 'etc/udev').exists())
                self.assertFalse((root / 'etc/modules-load.d').exists())
                if override is None:
                    self.assertFalse(local.exists())
                else:
                    self.assertEqual(local.read_text(), f'options evdi initial_device_count={override}\n')
        probe = SOURCE + 'activate_packaged_system() { printf "%s\\n" "$@"; }; system_setup_main --activate-packaged'
        result = subprocess.run(['bash', '-eu', '-c', probe], capture_output=True, text=True, check=True)
        self.assertEqual(result.stdout.splitlines(), [str(ROOT/'scripts')])
        hook = (ROOT / 'packaging/arch/blent.install').read_text()
        self.assertIn('setup-system.sh --activate-packaged', hook)

    def test_t1711_ready_and_deferred_setup_have_consistent_files(self):
        for evdi, gpu in [(0, 0), (1, 0), (0, 1), (1, 1)]:
            with self.subTest(evdi=evdi,gpu=gpu), tempfile.TemporaryDirectory() as directory:
                root=Path(directory)
                result=self.exercise(root,evdi=evdi,gpu=gpu)
                self.assertEqual(result.returncode,0,result.stdout+result.stderr)
                self.assertEqual((root/'etc/modules-load.d/blent.conf').read_bytes(),(ROOT/'packaging/blent-modules.conf').read_bytes())
                self.assertEqual((root/'etc/udev/rules.d/60-blent-uinput.rules').read_bytes(),(ROOT/'packaging/60-blent-uinput.rules').read_bytes())
                calls=(root/'calls').read_text()
                self.assertLess(calls.index('gpu-boot-order.sh'),calls.index('setup-evdi.sh'))
                self.assertIn('udevadm control --reload',calls)
                self.assertIn('udevadm trigger --name-match=uinput',calls)
                self.assertEqual('EVDI activation deferred' in result.stderr,evdi != 0)

    def test_t1711_reinstall_preserves_evdi_but_updates_owned_rule(self):
        with tempfile.TemporaryDirectory() as directory:
            root=Path(directory);config=root/'etc/modprobe.d/blent-evdi.conf'
            config.parent.mkdir(parents=True);config.write_text('options evdi initial_device_count=4 initial_loglevel=5\n')
            rule=root/'etc/udev/rules.d/60-blent-uinput.rules';rule.parent.mkdir(parents=True);rule.write_text('obsolete owned rule')
            result=self.exercise(root)
            self.assertEqual(result.returncode,0,result.stderr)
            self.assertEqual(config.read_text(),'options evdi initial_device_count=4 initial_loglevel=5\n')
            self.assertEqual(rule.read_bytes(),(ROOT/'packaging/60-blent-uinput.rules').read_bytes())

    def test_t1711_native_activation_failures_are_reported(self):
        for fail in ['module','udev']:
            with self.subTest(fail=fail),tempfile.TemporaryDirectory() as directory:
                result=self.exercise(Path(directory),fail=fail)
                self.assertEqual(result.returncode,0,result.stderr)
                self.assertIn('manual activation',result.stderr)

    def test_t1711_configuration_failure_stops_activation(self):
        with tempfile.TemporaryDirectory() as directory:
            root=Path(directory);(root/'etc').write_text('not a directory')
            result=self.exercise(root)
            self.assertNotEqual(result.returncode,0)
            self.assertFalse((root/'calls').exists())

    def test_t2019_interactive_setup_reports_activation_failure(self):
        for fail, evdi in [('', 0), ('module', 0), ('udev', 0), ('', 1)]:
            with self.subTest(fail=fail, evdi=evdi), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                result = self.exercise(root, fail=fail, evdi=evdi, mode='strict')
                self.assertEqual(result.returncode, int(bool(fail or evdi)), result.stderr)
                self.assertIn('setup-evdi.sh', (root/'calls').read_text())

    def test_t2111_setup_reports_structured_result_and_boot_capacity(self):
        cases = [
            ('', 0, None, 'uinput=ok evdi=ready boot-capacity=1'),
            ('', 1, None, 'uinput=ok evdi=deferred boot-capacity=1'),
            ('udev', 1, None, 'uinput=failed evdi=deferred boot-capacity=1'),
            ('', 1, 'options evdi initial_device_count=4 initial_loglevel=3\n', 'uinput=ok evdi=deferred boot-capacity=4'),
            ('', 0, '# options evdi initial_device_count=9\noptions evdi initial_loglevel=3\n', 'uinput=ok evdi=ready boot-capacity=unknown'),
            ('', 0, 'options evdi initial_device_count=x\n', 'uinput=ok evdi=ready boot-capacity=unknown'),
            ('', 0, 'options evdi initial_device_count=-1\n', 'uinput=ok evdi=ready boot-capacity=unknown'),
            ('', 0, 'options other initial_device_count=3\n', 'uinput=ok evdi=ready boot-capacity=unknown'),
            ('', 0, 'options evdi initial_device_count=2\noptions evdi initial_device_count=3\n', 'uinput=ok evdi=ready boot-capacity=3'),
            ('', 0, '', 'uinput=ok evdi=ready boot-capacity=unknown'),
        ]
        for fail, evdi, existing, expected in cases:
            with self.subTest(fail=fail, evdi=evdi, existing=existing), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                if existing is not None:
                    config = root/'etc/modprobe.d/blent-evdi.conf'
                    config.parent.mkdir(parents=True)
                    config.write_text(existing)
                result = self.exercise(root, fail=fail, evdi=evdi, mode='strict')
                self.assertEqual(result.stdout.splitlines()[-1], 'blent-setup-result: ' + expected, result.stderr)

    def test_t2355_effective_boot_options_include_continuations_and_other_files(self):
        from system_setup_fixture import SOURCE
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            base = root / 'blent-evdi.conf'
            base.write_text('options evdi initial_device_count=1\n')
            (root / 'override.conf').write_text('options evdi ' + chr(92) + '\n initial_device_count=4\n')
            command = SOURCE + 'modprobe() { command modprobe -C "$CONFIG" "$@"; }; evdi_boot_capacity'
            result = subprocess.run(['bash', '-eu', '-c', command, 'fixture', str(base)],
                                    env=dict(os.environ, CONFIG=directory), capture_output=True, text=True)
            self.assertEqual((result.returncode, result.stdout), (0, '4\n'), result.stderr)

    def test_t2111_unreadable_boot_configuration_is_unknown(self):
        from system_setup_fixture import SOURCE
        with tempfile.TemporaryDirectory() as directory:
            command = SOURCE + 'modprobe() { echo "options evdi initial_device_count=7"; return 1; }; evdi_boot_capacity\n'
            for path in [Path(directory)/'missing.conf', Path(directory)]:
                result = subprocess.run(['bash', '-eu', '-c', command, 'fixture', str(path)], capture_output=True, text=True)
                self.assertEqual((result.returncode, result.stdout), (0, 'unknown\n'), result.stderr)

    def test_t1711_entry_validates_arguments_and_passes_literal_paths(self):
        program = ROOT / 'scripts/setup-system.sh'
        for args in [[], ['one', 'two']]:
            result = subprocess.run(['bash', str(program), *args], capture_output=True, text=True)
            self.assertEqual(result.returncode, 2)
            self.assertIn('Usage:', result.stderr)
        command = '''source "$1"
setup_system() { printf '%s\n' "$@"; }
system_setup_main "$2"
'''
        resource = "resource ' % $ path"
        result = subprocess.run(['bash', '-eu', '-c', command, 'fixture', str(program), resource],capture_output=True,text=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout.splitlines(), ['/etc', resource, str(ROOT/'scripts'), '/sys/class/drm', '/run/systemd/system'])

    def test_t1711_boot_publication_failure_and_concurrent_owner_preserve_files(self):
        from system_setup_fixture import SOURCE
        for boundary in ['install', 'ln']:
            with self.subTest(boundary=boundary), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                failure = 'install() { return 7; }' if boundary == 'install' else 'ln() { printf "external\n" > "${@: -1}"; return 1; }'
                command = SOURCE + failure + '\npreserve_evdi_config "$1" "$2"\n'
                result = subprocess.run(['bash', '-eu', '-c', command, 'fixture', str(ROOT/'packaging/blent-evdi.conf'), str(root/'config')],capture_output=True,text=True)
                self.assertEqual(result.returncode, 7 if boundary == 'install' else 0, result.stderr)
                self.assertEqual(list(root.glob('.blent-evdi.*')), [])
                if boundary == 'ln': self.assertEqual((root/'config').read_text(), 'external\n')
                else: self.assertFalse((root/'config').exists())


if __name__=='__main__':unittest.main()
