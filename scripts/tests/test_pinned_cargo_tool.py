"""T2840: a restored pinned cargo tool is reused only for the same version and toolchain."""
from pathlib import Path
import os
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / 'scripts/ci/pinned-cargo-tool.sh'

FAKE_CARGO = '''#!/usr/bin/env bash
set -eu
echo "$*" >> "$FAKE_LOG"
root=${@: -1}
mkdir -p "$root/bin"
printf '#!/usr/bin/env bash\\necho "cargo-llvm-cov %s"\\n' "$FAKE_INSTALLS_VERSION" > "$root/bin/cargo-llvm-cov"
chmod +x "$root/bin/cargo-llvm-cov"
'''


class PinnedCargoToolTest(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        base = Path(self.temporary.name)
        self.bin, self.root, self.log = base / 'bin', base / 'cache/tool', base / 'cargo.log'
        self.bin.mkdir()
        (self.bin / 'cargo').write_text(FAKE_CARGO)
        self.rustc('rustc 1.0.0')
        for name in ('cargo', 'rustc'):
            (self.bin / name).chmod(0o755)

    def tearDown(self):
        self.temporary.cleanup()

    def rustc(self, version):
        (self.bin / 'rustc').write_text(f'#!/usr/bin/env bash\necho "{version}"\n')
        (self.bin / 'rustc').chmod(0o755)

    def run_tool(self, installs='0.8.7'):
        env = dict(os.environ, PATH=f'{self.bin}:{os.environ["PATH"]}', FAKE_LOG=str(self.log),
                   FAKE_INSTALLS_VERSION=installs)
        return subprocess.run(['bash', str(SCRIPT), 'cargo-llvm-cov', '0.8.7', str(self.root)],
                              env=env, capture_output=True, text=True)

    def installs(self):
        return self.log.read_text().count('install') if self.log.exists() else 0

    def test_t2840_cold_install_then_warm_reuse_without_cargo(self):
        cold = self.run_tool()
        self.assertEqual(cold.returncode, 0, cold.stderr)
        self.assertEqual(cold.stdout.strip(), f'{self.root}/bin')
        self.assertIn('install cargo-llvm-cov --version 0.8.7 --locked --root', self.log.read_text())
        warm = self.run_tool()
        self.assertEqual(warm.returncode, 0, warm.stderr)
        self.assertIn('Reusing cargo-llvm-cov 0.8.7', warm.stderr)
        self.assertEqual(self.installs(), 1)

    def test_t2840_changed_toolchain_or_version_reinstalls(self):
        self.assertEqual(self.run_tool().returncode, 0)
        self.rustc('rustc 1.1.0')
        self.assertEqual(self.run_tool().returncode, 0)
        self.assertEqual(self.installs(), 2)
        (self.root / 'bin/cargo-llvm-cov').write_text('#!/usr/bin/env bash\necho "cargo-llvm-cov 0.8.6"\n')
        self.assertEqual(self.run_tool().returncode, 0)
        self.assertEqual(self.installs(), 3)
        (self.root / 'bin/cargo-llvm-cov').unlink()
        self.assertEqual(self.run_tool().returncode, 0)
        self.assertEqual(self.installs(), 4)

    def test_t2840_wrong_installed_version_and_bad_arguments_fail(self):
        failed = self.run_tool(installs='0.9.0')
        self.assertEqual(failed.returncode, 1)
        self.assertIn('failed verification', failed.stderr)
        self.assertEqual(failed.stdout, '')
        usage = subprocess.run(['bash', str(SCRIPT), 'cargo-llvm-cov'], capture_output=True, text=True)
        self.assertEqual(usage.returncode, 2)
        self.assertIn('usage', usage.stderr)


if __name__ == '__main__':
    unittest.main()
