"""T2830: exercise Android development entry points without a device or SDK."""
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]


class MakeAndroidTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory(prefix='blent android ')
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        shutil.copy(ROOT / 'Makefile', self.root)
        (self.root / 'packaging').mkdir()
        shutil.copy(ROOT / 'packaging/linux-payload.conf', self.root / 'packaging')
        (self.root / 'android').mkdir()
        for path in ('android/gradlew', 'adb'):
            stub = self.root / path
            stub.write_text('#!/bin/sh\necho "${0##*/} $*" >>calls\n')
            stub.chmod(0o700)

    def test_t2830_reuse_and_explicit_one_shot(self):
        (self.root / 'android-once').touch()
        for target in ('android', 'android', 'android-once', 'android-install'):
            subprocess.run(['make', target, 'ADB=./adb'], cwd=self.root, check=True,
                           stdout=subprocess.DEVNULL)
        normal = 'gradlew assembleDebug'
        self.assertEqual((self.root / 'android/calls').read_text().splitlines(),
                         [normal, normal, normal + ' --no-daemon', normal])
        self.assertEqual((self.root / 'calls').read_text().splitlines(),
                         ['adb install -r -g android/app/build/outputs/apk/debug/app-debug.apk'])

    def test_t2830_failed_build_prevents_install(self):
        (self.root / 'android/gradlew').write_text('#!/bin/sh\nexit 1\n')
        result = subprocess.run(['make', 'android-install', 'ADB=./adb'],
                                cwd=self.root, capture_output=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse((self.root / 'calls').exists())
