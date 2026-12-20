"""ADB benchmark lifecycle regressions."""
import importlib.util
from pathlib import Path
import subprocess
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch

BENCHMARKS = Path(__file__).resolve().parents[1] / 'benchmarks'
sys.path.insert(0, str(BENCHMARKS))


def load(name):
    spec = importlib.util.spec_from_file_location(name, BENCHMARKS / (name + '.py'))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


class StopTrial(Exception):
    pass


class BenchmarkForegroundTests(unittest.TestCase):
    def command(self, parts, **options):
        self.commands.append(parts[3:])
        if 'sha256sum' in parts:
            output = 'a' * 64 + '  /data/app/base.apk'
        elif 'pm' in parts:
            output = 'package:/data/app/base.apk'
        elif 'dumpsys' in parts:
            output = 'topResumedActivity=ActivityRecord{0 u0 io.github.geraldo_netto.blent/com.blent.MainActivity t1}'
        elif 'start' in parts and 'io.github.geraldo_netto.blent/com.blent.MainActivity' not in parts:
            raise StopTrial
        else:
            output = ''
        return subprocess.CompletedProcess(parts, 0, output, '')

    def test_t2838_chunk_sweep_matches_current_camera_wire(self):
        profile = load("camera_chunk_profile")
        hashes = profile.verify_source()
        self.assertEqual({Path(path).name for path in hashes},
                         {"CameraWire.kt", "CameraChunkProfileActivity.kt"})

    def test_t2259_cleanup_preserves_foreground_after_interrupted_trial(self):
        for name in ('camera-chunks', 'camera-socket-run', 'shared-usb', 'thread-ramp-encoder'):
            with self.subTest(driver=name), tempfile.TemporaryDirectory() as path:
                self.commands = []
                root = Path(path)
                args = SimpleNamespace(serial='isolated-device', output=root / 'output', fixture=root / 'fixture',
                                       repeats=1, trace=False, source=root / 'source', policies=root / 'policies',
                                       ffmpeg=root / 'ffmpeg')
                with args.source.open('wb') as source:
                    source.truncate(1280 * 800 * 3 // 2 * 360)
                module = load(name)
                with patch.object(subprocess, 'run', side_effect=self.command):
                    with self.assertRaises(StopTrial):
                        self.run_interrupted(module, name, args)
                self.assertFalse(any(command[:3] == ['shell', 'am', 'start'] and
                                     'io.github.geraldo_netto.blent/com.blent.MainActivity' in command
                                     for command in self.commands), self.commands)

    def run_interrupted(self, module, name, args):
        if name == 'camera-chunks':
            module.run(args)
        elif name == 'camera-socket-run':
            process = SimpleNamespace(returncode=0, wait=Mock(return_value=0))
            with patch.object(module, 'port_file', side_effect=StopTrial), \
                    patch.object(subprocess, 'Popen', return_value=process):
                try:
                    module.run(args)
                finally:
                    process.wait.assert_called_once_with()
        elif name == 'shared-usb':
            with patch.object(module, 'one', side_effect=StopTrial):
                module.run(args)
        else:
            with patch.object(module.C, 'metadata', return_value={}), \
                    patch.object(module.owned, 'output', return_value=b'fixture ffmpeg'), \
                    patch.object(module, 'trial', side_effect=StopTrial):
                module.run(args)
