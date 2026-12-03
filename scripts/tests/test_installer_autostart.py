"""T1942: reinstalling into another BIN_DIR retargets an existing direct login entry."""
from pathlib import Path
import subprocess
import tempfile
import unittest

from shell_fixture import run

ROOT = Path(__file__).resolve().parents[2]
SOURCE = (ROOT / 'scripts/install.sh').read_text().removesuffix('main "$@"\n')
SCRIPTS = ROOT / 'scripts'
SYSTEMCTL = '''
systemctl() {
    case "$2" in
        daemon-reload) return "$MANAGER" ;;
        is-enabled) return 1 ;;
        *) return 0 ;;
    esac
}
'''


def direct_entry(binary, template=SCRIPTS / 'blent-autostart.desktop'):
    return subprocess.run(['bash', str(SCRIPTS / 'write-desktop-entry.sh'), str(binary), str(template), 'start'],
                          check=True, capture_output=True, text=True).stdout


class InstallerAutostartTest(unittest.TestCase):
    def install(self, root, manager, existing):
        config = root / 'config'
        entry = config / 'autostart/blent.desktop'
        if existing is not None:
            entry.parent.mkdir(parents=True)
            entry.write_text(existing)
        script = (SOURCE + '\nSCRIPT_DIR=$1\nCONFIG_BASE=$2\nBIN_DIR=$3\nMANAGER=$4\n' + SYSTEMCTL
                  + 'install_user_service no-enable\n')
        result = run(script, [SCRIPTS, config, root / 'new bin', manager], cwd=ROOT,
                     capture_output=True, text=True)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(sorted(p.name for p in entry.parent.glob('.blent.*')), [])
        return entry

    def test_t1942_direct_entry_follows_the_new_program_directory(self):
        for manager in [0, 1]:
            with self.subTest(manager=manager), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                old = direct_entry(root / 'old bin/blent')
                entry = self.install(root, manager, old.replace('NoDisplay=true', 'NoDisplay=true\nX-Custom=kept'))
                expected = direct_entry(root / 'new bin/blent')
                self.assertEqual(entry.read_text(), expected.replace('NoDisplay=true', 'NoDisplay=true\nX-Custom=kept'),
                                 'T1942: login still starts the previous daemon path')

    def test_t1942_disabled_autostart_is_not_created(self):
        for manager in [0, 1]:
            with self.subTest(manager=manager), tempfile.TemporaryDirectory() as temporary:
                entry = self.install(Path(temporary), manager, None)
                self.assertFalse(entry.exists(), 'T1942: reinstall enabled login startup')

    def test_t1942_service_entry_keeps_its_route(self):
        service = (SCRIPTS / 'blent-service-autostart.desktop').read_text()
        for manager in [0, 1]:
            with self.subTest(manager=manager), tempfile.TemporaryDirectory() as temporary:
                entry = self.install(Path(temporary), manager, service)
                self.assertEqual(entry.read_text(), service)


if __name__ == '__main__':
    unittest.main()
