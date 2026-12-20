"""T1360: execute the CI release selection against real Cargo feature gates."""
from pathlib import Path
import os
import re
import shlex
import shutil
import subprocess
import tempfile
import tomllib
import unittest

ROOT = Path(__file__).resolve().parents[2]


def package_fixture(root, package):
    original = tomllib.loads((ROOT / package / 'Cargo.toml').read_text())
    name = original['package']['name']
    directory = root / package
    directory.mkdir()
    manifest = [f'[package]\nname = "{name}"\nversion = "0.0.0"\nedition = "2021"', '[features]']
    manifest.extend(f'{feature} = []' for feature in original.get('features', {}))
    dependency = original.get('target', {}).get('cfg(target_os = "linux")', {}).get('dependencies', {}).get('blent')
    if dependency:
        manifest.append('[dependencies]\nblent = { path = "../host", features = ' + repr(dependency['features']) + ' }')
    (directory / 'lib.rs').write_text('')
    manifest.append('[lib]\npath = "lib.rs"')
    targets = [*original.get('bin', []), {'name': name}]
    for target in targets:
        binary = target['name']
        manifest.append(f'[[bin]]\nname = "{binary}"\npath = "{binary}.rs"')
        manifest.append('required-features = ' + repr(target.get('required-features', [])))
        (directory / f'{binary}.rs').write_text('fn main() { println!("fresh-' + binary + '"); }\n')
    (directory / 'Cargo.toml').write_text('\n'.join(manifest) + '\n')


class CiArtifactsTest(unittest.TestCase):
    def test_t2834_no_audio_build(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            self.verify_build(root, 'make build', {'blent', 'blent-gui', 'blent-usb-broker'}, False)
            self.assertFalse((root/'target/release/blent-audio').exists())
            subprocess.run(['make', 'build-audio'], cwd=root, check=True, capture_output=True,
                           env=dict(os.environ, CARGO_TARGET_DIR=str(root/'target'), CARGO_NET_OFFLINE='true'))
            self.assertTrue((root/'target/release/blent-audio').exists())

    def test_t1360_release_build_produces_every_advertised_rust_binary(self):
        workflow = (ROOT / '.github/workflows/build.yml').read_text()
        command = re.search(r'name: Build daemon and GUI\n\s+run: (.+)', workflow).group(1)
        self.assertEqual(command, 'make build', 'T2828: use the locked release recipe')
        binaries = set(re.findall(r'target/release/(blent[\w-]*)', workflow)) - {'blent-usb-io'}
        self.assertEqual(binaries, {'blent', 'blent-gui', 'blent-usb-broker'})
        for stale in [False, True]:
            with self.subTest(stale=stale), tempfile.TemporaryDirectory() as temporary:
                self.verify_build(Path(temporary), command, binaries, stale)

    def workspace(self, root):
        (root / 'Cargo.toml').write_text('[workspace]\nmembers = ["host", "host/audio", "gui"]\nresolver = "2"\n')
        for package in ['host', 'host/audio', 'gui']:
            package_fixture(root, package)
        for name in ['Makefile', 'packaging/linux-payload.conf', 'packaging/appimage/rust_build.py']:
            (root/name).parent.mkdir(exist_ok=True, parents=True)
            shutil.copy(ROOT/name, root/name)
        for directory in ['evdi', 'accessory']:
            folder = root/'host'/directory
            folder.mkdir()
            (folder/'Makefile').write_text('all:\n\tmkdir -p "$$(dirname "$(OUTPUT)")"\n'
                                           '\tprintf "#!/bin/sh\\nexit 0\\n" > "$(OUTPUT)"\n'
                                           '\tchmod +x "$(OUTPUT)"\n')

    def verify_build(self, root, command, binaries, stale):
        self.workspace(root)
        output = root / 'target/release'
        output.mkdir(parents=True)
        if stale:
            (output / 'blent-usb-broker').write_text('stale broker')
        env = dict(os.environ, CARGO_TARGET_DIR=str(root / 'target'), CARGO_NET_OFFLINE='true')
        rejected = subprocess.run(shlex.split(command), cwd=root, env=env, text=True, capture_output=True)
        self.assertNotEqual(rejected.returncode, 0)
        self.assertIn('--locked', rejected.stderr)
        self.assertFalse((root/'Cargo.lock').exists())
        subprocess.run(['cargo', 'generate-lockfile', '--offline'], cwd=root, env=env, check=True)
        built = subprocess.run(shlex.split(command), cwd=root, env=env, text=True, capture_output=True)
        self.assertEqual(built.returncode, 0, built.stderr)
        for helper in [root/'host/evdi/evdi_helper', output/'blent-usb-io']:
            self.assertTrue(helper.is_file() and os.access(helper, os.X_OK))
        for binary in sorted(binaries):
            path = output / binary
            self.assertTrue(path.is_file(), f'T1360: CI omitted {binary}')
            self.assertTrue(os.access(path, os.X_OK), f'T1360: reused stale {binary}')
            self.assertEqual(subprocess.check_output([str(path)], text=True), f'fresh-{binary}\n')


if __name__ == '__main__':
    unittest.main()
