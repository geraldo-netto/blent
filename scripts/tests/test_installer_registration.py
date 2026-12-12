"""T1962: one user registration owner through final publication, across installer types."""
from pathlib import Path
import subprocess
import time
import unittest

import test_appimage

REPO = Path(__file__).resolve().parents[2]
SOURCE = (REPO / 'scripts/install.sh').read_text().removesuffix('main "$@"\n')
PROGRAMS = ['blent', 'blent-gui', 'blent-audio', 'blent-usb-broker', 'blent-usb-io', 'evdi_helper']
SOURCE_INSTALL = '''
PROJECT_DIR=$1
BIN_DIR=$2
SCRIPT_DIR=$3
systemctl() { case "$2" in is-enabled) return 1 ;; *) return 0 ;; esac; }
gtk-update-icon-cache() { :; }
kbuildsycoca6() { :; }
if [[ -n ${T1962_GATE:-} ]]; then
    eval "$(declare -f install_icons | sed '1s/install_icons/published_icons/')"
    install_icons() {
        published_icons || return
        touch "$T1962_GATE/reached"
        while [[ -e $T1962_GATE/hold ]]; do sleep 0.01; done
    }
fi
install_files no-enable
'''
APPIMAGE_GATE = '''#!/bin/bash
if [[ -n ${T1962_GATE:-} && ${@: -1} == */applications/blent.desktop ]]; then
    touch "$T1962_GATE/reached"
    while [[ -e $T1962_GATE/hold ]]; do sleep 0.01; done
fi
exec /usr/bin/mv "$@"
'''


class RegistrationLockTest(unittest.TestCase):
    def setUp(self):
        self.image = test_appimage.AppImageTest()
        self.image.setUp()
        self.addCleanup(self.image.doCleanups)
        self.image.installer_fixture()
        self.image.write(self.image.app / 'usr/bin/mv', APPIMAGE_GATE)
        self.root = self.image.root
        self.env = self.image.env
        self.project = self.root / 'project'
        (self.project / 'bin').mkdir(parents=True)
        for name in PROGRAMS:
            self.image.write(self.project / 'bin' / name, '#!/bin/sh\nexit 0\n')
        (self.project / 'scripts').mkdir()
        (self.project / 'packaging').mkdir()
        (self.project / 'packaging/linux-payload.conf').write_bytes((REPO / 'packaging/linux-payload.conf').read_bytes())
        (self.project / 'scripts/user-registration.sh').write_bytes((REPO / 'scripts/user-registration.sh').read_bytes())
        (self.project / 'scripts/source-install.sh').write_text(SOURCE + SOURCE_INSTALL)
        self.gate = self.root / 'gate'
        self.gate.mkdir()

    def source(self, prefix, gated=False):
        environment = dict(self.env, T1962_GATE=str(self.gate)) if gated else self.env
        return subprocess.Popen(['bash', str(self.project / 'scripts/source-install.sh'), str(self.project),
                                 str(self.root / prefix), str(REPO / 'scripts')],
                                env=environment, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)

    def appimage(self, gated=False):
        environment = dict(self.env, T1962_GATE=str(self.gate)) if gated else self.env
        return subprocess.Popen([str(self.image.app / 'AppRun'), '--install-user'], env=environment,
                                stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)

    def finish(self, process):
        output, errors = process.communicate(timeout=20)
        return process.returncode, output + errors

    def hold(self, start):
        (self.gate / 'hold').touch()
        first = start()
        deadline = time.monotonic() + 10
        while not (self.gate / 'reached').exists():
            if first.poll() is not None:
                self.fail('T1962: first installer ended before the gate: ' + ''.join(first.communicate()))
            self.assertLess(time.monotonic(), deadline, 'T1962: publication gate not reached')
            time.sleep(0.01)
        return first

    def registration(self):
        desktop = Path(self.env['XDG_DATA_HOME']) / 'applications/blent.desktop'
        service = Path(self.env['XDG_CONFIG_HOME']) / 'systemd/user/blent.service'
        return desktop.read_text(), service.read_text()

    def assert_source_owner(self, prefix):
        desktop, service = self.registration()
        self.assertIn(str(self.root / prefix / 'blent-gui'), desktop, 'T1962: menu belongs to another install')
        self.assertIn(str(self.root / prefix / 'blent'), service, 'T1962: daemon belongs to another install')

    def interleave(self, first, second):
        held = self.hold(first)
        try:
            code, output = self.finish(second())
        finally:
            (self.gate / 'hold').unlink(missing_ok=True)
            first_code, first_output = self.finish(held)
        self.assertEqual(first_code, 0, first_output)
        self.assertNotEqual(code, 0, 'T1962: competing registration claimed success: ' + output)
        self.assertIn('Another Blent installation', output)

    def test_t1962_source_installs_with_distinct_program_directories(self):
        self.interleave(lambda: self.source('first bin', True), lambda: self.source('second bin'))
        self.assert_source_owner('first bin')
        self.assertFalse((self.root / 'second bin/blent').exists())
        retry = self.finish(self.source('second bin'))
        self.assertEqual(retry[0], 0, retry[1])
        self.assert_source_owner('second bin')

    def test_t1962_appimage_cannot_register_during_source_install(self):
        self.interleave(lambda: self.source('first bin', True), self.appimage)
        self.assert_source_owner('first bin')

    def test_t1962_source_cannot_register_during_appimage_install(self):
        self.interleave(lambda: self.appimage(True), lambda: self.source('second bin'))
        desktop, service = self.registration()
        self.assertNotIn(str(self.root / 'second bin'), desktop + service,
                         'T1962: source install published during AppImage registration')
        self.assertFalse((self.root / 'second bin/blent').exists())


if __name__ == '__main__':
    unittest.main()
