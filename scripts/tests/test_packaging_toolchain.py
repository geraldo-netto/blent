"""T1808: GUI and release packaging use a compatible, ABI-stable toolchain."""
from pathlib import Path
import re
import unittest

ROOT = Path(__file__).resolve().parents[2]


class PackagingToolchainTest(unittest.TestCase):
    def test_t1808_pinned_toolchain_meets_gui_minimum_on_debian_12(self):
        source = (ROOT/'packaging/ci/Dockerfile').read_text()
        image = re.search(r'^FROM rust:(\d+)\.(\d+)-bookworm@sha256:([0-9a-f]{64})$', source, re.M)
        self.assertIsNotNone(image, 'T1808: pin the Debian 12 image by digest')
        self.assertGreaterEqual(tuple(map(int, image.group(1, 2))), (1, 95))
        self.assertIn('Rust ' + '.'.join(image.group(1, 2)) + ' on Debian 12',
                      (ROOT/'docs/development.md').read_text())

    def test_t2738_container_provides_checksum_pinned_python_with_data_filter(self):
        source = (ROOT/'packaging/ci/Dockerfile').read_text()
        version = re.search(r'^ARG BLENT_PACKAGE_PYTHON_VERSION=(3)\.(\d+)\.(\d+)$', source, re.M)
        self.assertIsNotNone(version, 'T2738: pin the packaging Python release')
        self.assertGreaterEqual(int(version.group(2)), 12, 'T2738: tarfile.data_filter needs 3.12+')
        self.assertRegex(source, re.compile(r'^ARG BLENT_PACKAGE_PYTHON_SHA256=[0-9a-f]{64}$', re.M))
        self.assertIn('sha256sum -c', source, 'T2738: verify the source archive before building')
        self.assertIn('from tarfile import data_filter', source, 'T2738: fail the image without the filter')
        entry = (ROOT/'packaging/build-packages.sh').read_text()
        self.assertIn('${BLENT_PACKAGE_PYTHON:-python3.12}', entry)
        self.assertRegex(source, r'/usr/local/bin/python3\.12\b', 'T2738: provide the default entry point')

    def test_t2882_login_shells_keep_the_rust_toolchain_on_path(self):
        source = (ROOT/'packaging/ci/Dockerfile').read_text()
        # build-packages.sh runs its container step through `bash -lc`, which resets PATH.
        self.assertIn('bash -lc', (ROOT/'packaging/build-packages.sh').read_text())
        self.assertRegex(source, re.compile(r'/etc/profile\.d/\S+\.sh', re.M),
                         'T2882: restore the toolchain PATH for login shells')
        self.assertIn('/usr/local/cargo/bin', source)
