"""T1971: generated geometry and camera timing are distinct probe modes."""
import contextlib
import hashlib
import importlib.util
import io
import json
from pathlib import Path
import sys
import subprocess
import tempfile
import unittest
from subprocess import CompletedProcess
from unittest.mock import patch


SOURCE = Path(__file__).resolve().parents[1] / 'benchmarks/android-camera-scale/observe.py'
SPEC = importlib.util.spec_from_file_location('camera_scale_observer', SOURCE)
OBSERVER = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(OBSERVER)
CHECK_SPEC = importlib.util.spec_from_file_location('camera_scale_check', SOURCE.with_name('check_pattern.py'))
CHECK = importlib.util.module_from_spec(CHECK_SPEC)
CHECK_SPEC.loader.exec_module(CHECK)


CASE = '0' * 8 + '-0000-4000-8000-' + '0' * 12
REPORT = dict(case=CASE, retired=True, recording=f'pattern-{CASE}.h264',
              recording_sha256=hashlib.sha256(b'Active Camera Clients:\n[]').hexdigest())


def args(result, *options):
    return ['observe.py', '--serial', 'tablet', '--camera', '0', '--input', '640x360',
            '--output', '800x450', '--scaled', '--result', str(result), *options]


class CameraScaleTimingTest(unittest.TestCase):
    def test_t2758_burst_requires_direct_matching_sizes(self):
        base = args("result.json", "--burst")
        for extra in ([], ["--pattern"]):
            with patch.object(sys, "argv", base + extra), contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
                OBSERVER.parse_options()
        base.remove("--scaled")
        with patch.object(sys, "argv", base), contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
            OBSERVER.parse_options()
        base[base.index("800x450")] = "640x360"
        with patch.object(sys, "argv", base):
            self.assertTrue(OBSERVER.parse_options().burst)

    def test_t2105_missing_report_waits_for_publication(self):
        publication = iter((False, True))

        def read(command, **_):
            if not next(publication):
                diagnostic = b"cat: files/result.json: No such file or directory"
                if "exec-out" in command:
                    return CompletedProcess(command, 0, diagnostic)
                return CompletedProcess(command, 1, b"", diagnostic)
            return CompletedProcess(command, 0, json.dumps(REPORT).encode())

        with patch.object(subprocess, "run", side_effect=read), \
                patch.object(OBSERVER, "active", side_effect=[True, False]), \
                patch.object(OBSERVER.time, "sleep"):
            self.assertEqual(OBSERVER.receive(OBSERVER.Device("tablet"), CASE), REPORT)

    def test_t2105_reads_final_report_after_retirement_observation(self):
        published = False

        def retired(_):
            nonlocal published
            published = True
            return False

        def read(command, **_):
            value = REPORT if published else {"case": "earlier"}
            return CompletedProcess(command, 0, json.dumps(value).encode())

        with patch.object(subprocess, "run", side_effect=read), \
                patch.object(OBSERVER, "active", side_effect=retired):
            self.assertEqual(OBSERVER.receive(OBSERVER.Device("tablet"), CASE), REPORT)

    def test_t2105_retired_case_requires_its_own_valid_report(self):
        for status, data, error in ((1, b"", RuntimeError),
                                    (0, b'{"case":"earlier"}', RuntimeError),
                                    (0, b"invalid JSON", json.JSONDecodeError)):
            with self.subTest(data=data), patch.object(OBSERVER, "active", return_value=False), \
                    patch.object(subprocess, "run", return_value=CompletedProcess([], status, data)), \
                    self.assertRaises(error):
                OBSERVER.receive(OBSERVER.Device("tablet"), CASE)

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
            self.assertEqual(json.loads(result.read_text()), REPORT)
            failed = Path(directory) / 'failed.json'
            with patch.object(sys, 'argv', args(failed, '--pattern')), \
                    patch.object(OBSERVER, 'active', return_value=False), \
                    patch.object(OBSERVER, 'receive', return_value={'error': 'encoder failed'}), \
                    patch.object(OBSERVER.Device, 'capture', return_value=b'Active Camera Clients:\n[]'):
                with self.assertRaises(RuntimeError):
                    OBSERVER.main()
            self.assertIn('encoder failed', failed.read_text())
            self.assertFalse(failed.with_suffix('.h264').exists())
            camera = Path(directory) / 'camera.json'
            self.observe(camera, ())
            self.assertFalse(camera.with_suffix('.h264').exists())

    def test_t1951_pattern_requires_the_scaled_renderer_before_adb(self):
        with tempfile.TemporaryDirectory() as directory:
            result = Path(directory) / 'result.json'
            for size in ['640x360', '800x450']:
                argv = [value for value in args(result, '--pattern') if value != '--scaled']
                argv[argv.index('--output') + 1] = size
                errors = io.StringIO()
                with self.subTest(size=size), patch.object(sys, 'argv', argv), \
                        patch.object(OBSERVER, 'active', side_effect=AssertionError('Reached ADB admission')), \
                        contextlib.redirect_stderr(errors), self.assertRaises(SystemExit) as rejected:
                    OBSERVER.main()
                self.assertEqual(rejected.exception.code, 2, 'T1951: direct pattern label admitted')
                self.assertIn('--scaled', errors.getvalue())
                self.assertFalse(result.exists())

    def test_t1951_equal_size_requests_label_the_actual_path(self):
        with tempfile.TemporaryDirectory() as directory:
            result = Path(directory) / 'result.json'
            for options, scaled in [(('--pattern',), True), ((), True), (('direct',), False)]:
                with self.subTest(options=options):
                    result.unlink(missing_ok=True)
                    result.with_suffix('.h264').unlink(missing_ok=True)
                    argv = args(result, *[o for o in options if o != 'direct'])
                    argv[argv.index('--output') + 1] = '640x360'
                    if not scaled:
                        argv.remove('--scaled')
                    command = self.observe_argv(argv)
                    self.assertEqual(command[command.index('scale') + 1], str(scaled).lower())

    @staticmethod
    def observe_argv(argv):
        with patch.object(sys, 'argv', argv), \
                patch.object(OBSERVER, 'active', return_value=False), \
                patch.object(OBSERVER, 'uuid4', return_value=CASE), \
                patch.object(OBSERVER, 'receive', return_value=REPORT), \
                patch.object(OBSERVER.Device, 'capture', return_value=b'Active Camera Clients:\n[]') as adb:
            OBSERVER.main()
        return next(call.args for call in adb.call_args_list if call.args[1] == 'am')

    @staticmethod
    def observe(result, options):
        with patch.object(sys, 'argv', args(result, *options)), \
                patch.object(OBSERVER, 'active', return_value=False), \
                patch.object(OBSERVER, 'uuid4', return_value=CASE), \
                patch.object(OBSERVER, 'receive', return_value=REPORT), \
                patch.object(OBSERVER.Device, 'capture', return_value=b'Active Camera Clients:\n[]') as adb:
            OBSERVER.main()
        return next(call.args for call in adb.call_args_list if call.args[1] == 'am')


class FakeTablet:
    """Private app files shared by interleaved trial cases."""
    def __init__(self, files):
        self.files, self.calls = dict(files), []

    def __call__(self, *command, **options):
        self.calls.append(command)
        if command[:2] == ('shell', 'dumpsys'):
            return b'Active Camera Clients:\n[]'
        if command[0] == 'exec-out' and command[-2] == 'cat':
            return self.files[command[-1]]
        if command[-3:-1] == ('rm', '-f'):
            self.files.pop(command[-1], None)
        return b''


class CameraScaleRecordingTest(unittest.TestCase):
    def run_pattern(self, result, tablet, report):
        with patch.object(sys, 'argv', args(result, '--pattern')), \
                patch.object(OBSERVER, 'active', return_value=False), \
                patch.object(OBSERVER, 'uuid4', return_value=report['case']), \
                patch.object(OBSERVER, 'receive', return_value=report), patch.object(OBSERVER.Device, 'capture', tablet):
            OBSERVER.main()

    def test_t1950_interleaved_cases_retrieve_only_their_own_clip(self):
        first, second = 'a' * 8 + '-1111-4111-8111-' + 'a' * 12, 'b' * 8 + '-2222-4222-8222-' + 'b' * 12
        clips = {first: b'first clip', second: b'second clip'}
        tablet = FakeTablet({f'files/pattern-{case}.h264': clip for case, clip in clips.items()}
                            | {'files/pattern.h264': b'second clip'})
        reports = {case: dict(case=case, retired=True, recording=f'pattern-{case}.h264',
                              recording_sha256=hashlib.sha256(clip).hexdigest()) for case, clip in clips.items()}
        with tempfile.TemporaryDirectory() as directory:
            for case in [first, second]:
                result = Path(directory) / f'{case}.json'
                self.run_pattern(result, tablet, reports[case])
                self.assertEqual(result.with_suffix('.h264').read_bytes(), clips[case],
                                 'T1950: clip retrieved from another case')
                self.assertNotIn(f'files/pattern-{case}.h264', tablet.files, 'T1950: case clip not cleaned up')
            self.assertEqual(tablet.files, {'files/pattern.h264': b'second clip'})

    def test_t1950_mismatched_or_unbound_clip_is_rejected_and_cleaned(self):
        case = 'c' * 8 + '-3333-4333-8333-' + 'c' * 12
        name = f'pattern-{case}.h264'
        good = dict(case=case, retired=True, recording=name, recording_sha256=hashlib.sha256(b'clip').hexdigest())
        for report in [dict(good, recording_sha256=hashlib.sha256(b'other').hexdigest()),
                       dict(good, recording='pattern.h264'), dict(good, recording_sha256='0' * 63),
                       {k: v for k, v in good.items() if k != 'recording'}]:
            with self.subTest(report=report), tempfile.TemporaryDirectory() as directory:
                tablet = FakeTablet({'files/' + name: b'clip'})
                result = Path(directory) / 'run.json'
                with self.assertRaises(RuntimeError):
                    self.run_pattern(result, tablet, report)
                self.assertFalse(result.with_suffix('.h264').exists())
                self.assertEqual(tablet.files, {}, 'T1950: rejected case left its clip')
                self.assertTrue(result.exists())

    def test_t1950_pattern_check_rejects_a_clip_from_another_case(self):
        with tempfile.TemporaryDirectory() as directory:
            result = Path(directory) / 'run.json'
            result.write_text(json.dumps(dict(REPORT, output='800x450', pattern_frames=30)))
            result.with_suffix('.h264').write_bytes(b'another case')
            with patch.object(CHECK, 'geometry', side_effect=AssertionError('Decoded unbound clip')), \
                    self.assertRaises(ValueError):
                CHECK.verify(result)

    @staticmethod
    def grayscale_pattern(sequence):
        frame = bytearray()
        for row in range(8):
            values = (32, 92) if row < 4 else (152, 212)
            frame.extend(bytes([values[0]]) * 64 + bytes([values[1]]) * 64)
        stripe = 4 * 128 + (sequence + 1) * 4
        frame[stripe:stripe + 4] = b'\xff' * 4
        return bytes(frame)

    def test_t2408_pattern_preserves_count_sequence_and_decoder_exit(self):
        frames = [self.grayscale_pattern(sequence) for sequence in range(30)]
        child_start = CHECK.owned.start
        for tag, payload, status, expected in [
            ('complete', b''.join(frames), 0, None),
            ('truncated', b''.join(frames)[:-1], 0, 'Expected 30 distinct'),
            ('extra frame', b''.join(frames + frames[:1]), 0, 'Expected 30 distinct'),
            ('beyond grant', b''.join(frames + frames[:1]) + b'X', 0, '31-frame limit'),
            ('wrong order', b''.join([frames[1], frames[0], *frames[2:]]), 0, 'Wrong stripe'),
            ('decoder failed after a bad frame', bytes(8 * 128 * 30), 17, subprocess.CalledProcessError),
        ]:
            with self.subTest(tag=tag), tempfile.TemporaryDirectory() as directory:
                result = Path(directory) / 'pattern.json'
                recording = result.with_suffix('.h264')
                recording.write_bytes(payload)
                result.write_text(json.dumps(dict(output='128x8', pattern_frames=30,
                                                  recording_sha256=hashlib.sha256(payload).hexdigest())))
                self.assert_decode_result(result, child_start, status, expected)

    def assert_decode_result(self, result, child_start, status, expected):
        children = []

        def fake_child(command, **options):
            self.assertEqual(command[command.index('-frames:v') + 1], '31')
            program = 'import sys; sys.stdout.buffer.write(open(sys.argv[1], "rb").read()); sys.exit(int(sys.argv[2]))'
            child = child_start([sys.executable, '-c', program, str(result.with_suffix('.h264')), str(status)], **options)
            children.append(child)
            return child

        with patch.object(CHECK, 'geometry'), patch.object(CHECK.owned, 'start', side_effect=fake_child):
            if expected is None:
                CHECK.verify(result)
            elif expected is subprocess.CalledProcessError:
                with self.assertRaises(subprocess.CalledProcessError) as failure:
                    CHECK.verify(result)
                self.assertEqual(failure.exception.returncode, status)
            else:
                with self.assertRaisesRegex(ValueError, expected):
                    CHECK.verify(result)
        self.assertEqual(len(children), 1)
        self.assertIsNotNone(children[0].returncode, 'decoder child was not reaped')
