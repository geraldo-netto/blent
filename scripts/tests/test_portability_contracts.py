"""T497: shipping rejects unknown/new glibc requirements and broken helper linkage."""
import fnmatch
import importlib.util
from pathlib import Path
import re
import tempfile
import unittest
from unittest.mock import patch

REPO = Path(__file__).resolve().parents[2]
spec = importlib.util.spec_from_file_location('portability', REPO / 'scripts/ci/verify-portability.py')
portability = importlib.util.module_from_spec(spec)
spec.loader.exec_module(portability)


class PortabilityContractsTest(unittest.TestCase):
    def test_t497_glibc_floor_checks_every_symbol_and_rejects_unknowns(self):
        for symbols, allowed in [('GLIBC_2.2.5 GLIBC_2.36', True), ('GLIBC_2.9 GLIBC_2.40', False),
                                 ('GLIBC_PRIVATE', False), ('', False)]:
            with self.subTest(symbols=symbols), patch.object(portability.subprocess, 'check_output', return_value=symbols):
                if allowed:
                    portability.report_abi(Path('fixture'), require_version=True)
                else:
                    with self.assertRaises(ValueError): portability.report_abi(Path('fixture'), require_version=True)

    def test_t497_bundle_requires_sibling_soname_and_origin_search(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root/'libevdi.so.1.15.0').touch()
            with patch.object(portability, 'report_abi') as abi:
                with self.assertRaisesRegex(ValueError, 'SONAME link'): portability.verify_bundle(root)
                self.assertEqual(abi.call_count, 6)
                (root/'libevdi.so.1').symlink_to('libevdi.so.1.15.0')
                self.check_dynamic(root)

    def test_t2396_bundle_allows_an_unversioned_dependency_but_requires_program_evidence(self):
        for missing in ('libevdi.so.1.15.0', 'blent-gui'):
            with self.subTest(missing=missing), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                (root / 'libevdi.so.1.15.0').touch()
                (root / 'libevdi.so.1').symlink_to('libevdi.so.1.15.0')
                with patch.object(portability.subprocess, 'check_output',
                                  side_effect=lambda command, **_: self.version_fixture(command, missing)):
                    if missing == 'blent-gui':
                        with self.assertRaisesRegex(ValueError, 'blent-gui.*no glibc'):
                            portability.verify_bundle(root)
                    else:
                        portability.verify_bundle(root)

    def version_fixture(self, command, missing):
        if command[0] == 'readelf':
            return '(RUNPATH) [$ORIGIN]\n(NEEDED) [libevdi.so.1]'
        return '' if Path(command[-1]).name == missing else 'GLIBC_2.9 GLIBC_2.36'

    def test_t718_audio_helper_must_meet_bundle_glibc_floor(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / 'libevdi.so.1.15.0').touch()
            (root / 'libevdi.so.1').symlink_to('libevdi.so.1.15.0')
            def output(command, **kwargs):
                if command[0] == 'readelf':
                    return '(RUNPATH) [$ORIGIN]\n(NEEDED) [libevdi.so.1]'
                return 'GLIBC_2.40' if Path(command[-1]).name == 'blent-audio' else 'GLIBC_2.36'
            with patch.object(portability.subprocess, 'check_output', side_effect=output):
                with self.assertRaisesRegex(ValueError, 'blent-audio.*exceeds 2.36'):
                    portability.report_abi(root / "blent-audio", require_version=True)

    def test_t1261_every_shipped_binary_is_checked(self):
        expected = {'blent', 'blent-gui', 'blent-usb-broker',
                    'blent-usb-io', 'evdi_helper', 'libevdi.so.1.15.0'}
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root/'libevdi.so.1.15.0').touch()
            (root/'libevdi.so.1').symlink_to('libevdi.so.1.15.0')
            with patch.object(portability, 'report_abi') as abi:
                with patch.object(portability.subprocess, 'check_output', return_value='(RUNPATH) [$ORIGIN]\n(NEEDED) [libevdi.so.1]'):
                    portability.verify_bundle(root)
            self.assertEqual(len(abi.call_args_list), 6)
            self.assertEqual({call.args[0].name for call in abi.call_args_list}, expected)
            self.assertEqual({call.args[0].name for call in abi.call_args_list if not call.kwargs['require_version']},
                             {'libevdi.so.1.15.0'})

    def test_t1261_usb_binaries_reject_new_and_unknown_abis(self):
        for binary in ('blent-usb-broker', 'blent-usb-io'):
            for symbols in ('GLIBC_2.40', 'GLIBC_PRIVATE', ''):
                with self.subTest(binary=binary, symbols=symbols):
                    self.reject_usb_abi(binary, symbols)

    def reject_usb_abi(self, binary, symbols):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root/'libevdi.so.1.15.0').touch()
            (root/'libevdi.so.1').symlink_to('libevdi.so.1.15.0')
            def output(command, **kwargs):
                if command[0] == 'readelf':
                    return '(RUNPATH) [$ORIGIN]\n(NEEDED) [libevdi.so.1]'
                return symbols if Path(command[-1]).name == binary else 'GLIBC_2.36'
            with patch.object(portability.subprocess, 'check_output', side_effect=output):
                with self.assertRaisesRegex(ValueError, binary):
                    portability.verify_bundle(root)

    def test_t1991_smoke_inputs_are_produced_uploaded_and_versioned_together(self):
        workflow = (REPO / '.github/workflows/portability.yml').read_text()
        block = re.search(r'name: portability-packages\n\s+path: \|\n((?:\s+dist/\S+\n)+)', workflow)
        uploaded = [line.strip().removeprefix('dist/') for line in block.group(1).splitlines()]
        producers = [REPO / 'scripts/ci/build-artifacts.sh', REPO / 'packaging/build-packages.sh']
        consumer = (REPO / 'scripts/ci/build-arch-package.sh').read_text()
        version = re.search(r'^VERSION = (\S+)$', (REPO / 'Makefile').read_text(), re.M).group(1)
        produced = {name for path in producers
                    for name in re.findall(r'-czf "dist/(blent-\$VERSION-[\w.-]+)"', path.read_text())}
        required = re.findall(r'"/artifacts/(blent-\$VERSION-[\w.-]+)"', consumer)
        self.assertEqual(set(required), {'blent-$VERSION-PKGBUILD.tar.gz', 'blent-$VERSION-linux-x86_64.tar.gz'})
        for name in required:
            with self.subTest(name=name):
                self.assertIn(name, produced, 'T1991: Arch input has no producer')
                published = name.replace('$VERSION', version)
                self.assertTrue(any(fnmatch.fnmatchcase(published, pattern) for pattern in uploaded),
                                f'T1991: {published} is not uploaded for the Arch job')
        # Producer and consumer select the same checkout version.
        self.assertIn("sed -n 's/^VERSION = //p' /source/Makefile)", consumer)
        for path in producers:
            self.assertIn("sed -n 's/^VERSION = //p' Makefile)", path.read_text())

    def test_t2883_offline_package_inventory_has_the_locked_graph(self):
        script = (REPO / 'scripts/ci/build-artifacts.sh').read_text()
        fetch = script.find('cargo fetch --locked --target x86_64-unknown-linux-gnu')
        self.assertGreaterEqual(fetch, 0, 'T2883: fetch the locked Linux graph before packaging')
        self.assertLess(fetch, script.index('bash packaging/build-packages.sh'))
        self.assertIn("['--offline', '--locked']", (REPO / 'packaging/appimage/rust_graph.py').read_text())

    def check_dynamic(self, root):
        needed = '(NEEDED) Shared library: [libevdi.so.1]'
        for dynamic, error in [(needed, 'load replaceable'), ('(RUNPATH) [$ORIGIN]', 'bundled libevdi'),
                               ('(RUNPATH) [$ORIGIN]\n' + needed, None)]:
            with self.subTest(dynamic=dynamic), patch.object(portability.subprocess, 'check_output', return_value=dynamic):
                if error:
                    with self.assertRaisesRegex(ValueError, error): portability.verify_bundle(root)
                else:
                    portability.verify_bundle(root)


if __name__ == '__main__':
    unittest.main()
