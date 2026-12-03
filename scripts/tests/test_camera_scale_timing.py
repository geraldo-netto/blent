"""T1971: generated geometry and camera timing are distinct probe modes."""
import contextlib
import importlib.util
import io
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch


SOURCE = Path(__file__).resolve().parents[1] / 'benchmarks/android-camera-scale/observe.py'
SPEC = importlib.util.spec_from_file_location('camera_scale_observer', SOURCE)
OBSERVER = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(OBSERVER)


def args(result, *options):
    return ['observe.py', '--serial', 'tablet', '--camera', '0', '--input', '640x360',
            '--output', '800x450', '--scaled', '--result', str(result), *options]


class CameraScaleTimingTest(unittest.TestCase):
    def test_t1971_pattern_rejects_explicit_timing_before_adb(self):
        with tempfile.TemporaryDirectory() as directory:
            result = Path(directory) / 'result.json'
            for option, value in (('--delay', '45'), ('--delay', '0'), ('--seconds', '10')):
                with self.subTest(option=option, value=value):
                    self.assert_timing_rejected(result, option, value)

    def assert_timing_rejected(self, result, option, value):
        errors = io.StringIO()
        with patch.object(sys, 'argv', args(result, '--pattern', option, value)), \
                patch.object(OBSERVER, 'active', side_effect=AssertionError('Reached ADB admission')), \
                contextlib.redirect_stderr(errors):
            with self.assertRaises(SystemExit) as rejected:
                OBSERVER.main()
        self.assertEqual(rejected.exception.code, 2)
        self.assertIn('camera timing', errors.getvalue())

    def test_t1971_only_camera_requests_send_timing(self):
        with tempfile.TemporaryDirectory() as directory:
            result = Path(directory) / 'result.json'
            for options, expected in ((('--pattern',), ()),
                                      ((), ('--ei', 'render_delay_ms', '0', '--ei', 'seconds', '10')),
                                      (('--delay', '45', '--seconds', '6'),
                                       ('--ei', 'render_delay_ms', '45', '--ei', 'seconds', '6'))):
                with self.subTest(options=options):
                    result.unlink(missing_ok=True)
                    command = self.observe(result, options)
                    timing = tuple(value for index, flag in enumerate(command) if flag == '--ei'
                                   for value in command[index:index + 3])
                    self.assertEqual(timing, expected)

    def test_t1949_pattern_reserves_distinct_outputs_before_adb(self):
        with tempfile.TemporaryDirectory() as directory:
            folder = Path(directory)
            for result in [folder / 'shared.h264', folder / 'shared.H264.h264']:
                with self.subTest(result=result), patch.object(sys, 'argv', args(result, '--pattern')), \
                        patch.object(OBSERVER, 'active', side_effect=AssertionError('Reached ADB admission')):
                    with self.assertRaises(ValueError):
                        OBSERVER.main()
                    self.assertFalse(result.exists(), 'T1949: rejected run created its result')
            result, clip = folder / 'run.json', folder / 'run.h264'
            clip.write_bytes(b'earlier evidence')
            with patch.object(sys, 'argv', args(result, '--pattern')), \
                    patch.object(OBSERVER, 'active', side_effect=AssertionError('Reached ADB admission')):
                with self.assertRaises(FileExistsError):
                    OBSERVER.main()
            self.assertEqual(clip.read_bytes(), b'earlier evidence', 'T1949: existing clip truncated')
            self.assertFalse(result.exists(), 'T1949: rejected run created its result')

    def test_t1949_admission_failure_releases_only_its_own_reservations(self):
        with tempfile.TemporaryDirectory() as directory:
            result = Path(directory) / 'run.json'
            with patch.object(sys, 'argv', args(result, '--pattern')), \
                    patch.object(OBSERVER, 'active', return_value=True):
                with self.assertRaises(RuntimeError):
                    OBSERVER.main()
            self.assertEqual(list(Path(directory).iterdir()), [])
            self.observe(result, ('--pattern',))
            self.assertEqual(result.with_suffix('.h264').read_bytes(), b'Active Camera Clients:\n[]')
            self.assertEqual(result.read_text(), '{"retired": true}\n')
            failed = Path(directory) / 'failed.json'
            with patch.object(sys, 'argv', args(failed, '--pattern')), \
                    patch.object(OBSERVER, 'active', return_value=False), \
                    patch.object(OBSERVER, 'receive', return_value={'error': 'encoder failed'}), \
                    patch.object(OBSERVER, 'adb', return_value=b'Active Camera Clients:\n[]'):
                with self.assertRaises(RuntimeError):
                    OBSERVER.main()
            self.assertIn('encoder failed', failed.read_text())
            self.assertFalse(failed.with_suffix('.h264').exists())
            camera = Path(directory) / 'camera.json'
            self.observe(camera, ())
            self.assertFalse(camera.with_suffix('.h264').exists())

    @staticmethod
    def observe(result, options):
        with patch.object(sys, 'argv', args(result, *options)), \
                patch.object(OBSERVER, 'active', return_value=False), \
                patch.object(OBSERVER, 'receive', return_value={'retired': True}), \
                patch.object(OBSERVER, 'adb', return_value=b'Active Camera Clients:\n[]') as adb:
            OBSERVER.main()
        return next(call.args for call in adb.call_args_list if call.args[2] == 'am')
