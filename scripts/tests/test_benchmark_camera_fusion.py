"""Fault and evidence checks for the local camera fusion pipe replay."""
from contextlib import contextmanager, redirect_stdout
import io
import os
from pathlib import Path
import subprocess
import sys
import unittest
from unittest.mock import Mock, patch

from test_benchmark_codec_artifacts import load

FUSION = load('camera-fusion')


def descriptor_open(descriptor):
    try:
        os.fstat(descriptor)
    except OSError:
        return False
    return True


@contextmanager
def observed_pipe():
    descriptors = []

    def allocate():
        pair = os.pipe()
        descriptors.extend(pair)
        return pair

    module = Mock(wraps=os)
    module.pipe.side_effect = allocate
    try:
        with patch.object(FUSION, 'os', module):
            yield descriptors
    finally:
        for descriptor in descriptors:
            if descriptor_open(descriptor):
                os.close(descriptor)


class CameraFusionTest(unittest.TestCase):
    def test_t2401_rejected_fused_filter_is_not_evidence_of_a_pipe_stall(self):
        command_for = FUSION.trial_command

        def rejected_filter(path, fused, sink):
            command = command_for(path, fused, sink)
            if fused:
                command[command.index('-filter_complex') + 1] = '[0:v]fixture_filter_does_not_exist[p]'
            return command

        stdout = io.StringIO()
        with patch.object(FUSION, 'trial_command', side_effect=rejected_filter), redirect_stdout(stdout):
            with self.assertRaisesRegex(RuntimeError, 'Fused FFmpeg.*fixture_filter_does_not_exist'):
                FUSION.main()
        self.assertEqual(stdout.getvalue(), '')

    def test_t2401_stall_requires_a_live_observation_and_blocked_sink(self):
        independent = dict(complete_preview_frames=300, exit_code=0)
        fused = dict(complete_preview_frames=12, first_byte_ms=50, preview_closed=False, intentionally_stopped=True, stderr='',
                     sink=dict(capacity_bytes=65536, pending_bytes=61696, write_poll_ready=False))
        FUSION.verify_trials(independent, fused)
        for change in (dict(preview_closed=True), dict(intentionally_stopped=False),
                       dict(complete_preview_frames=300), dict(first_byte_ms=None), dict(stderr='fixture filter failure'),
                       dict(sink=dict(fused['sink'], write_poll_ready=True)),
                       dict(sink=dict(fused['sink'], pending_bytes=0))):
            with self.subTest(change=change), self.assertRaises(RuntimeError):
                FUSION.verify_trials(independent, dict(fused, **change))

    def test_t2400_spawn_failure_closes_both_owned_pipe_ends(self):
        failure = OSError('fixture could not start camera process')
        with observed_pipe() as descriptors, patch.object(subprocess, 'Popen', side_effect=failure):
            with self.assertRaises(OSError) as actual:
                FUSION.trial(Path('unused.h264'), False)
            self.assertIs(actual.exception, failure)
            self.assertEqual(len(descriptors), 2)
            self.assertEqual([fd for fd in descriptors if descriptor_open(fd)], [])

    def test_t2400_observation_failure_preserves_cause_and_retires_child(self):
        failure = OSError('fixture video observation failed')
        command = [sys.executable, '-c', 'import threading; threading.Event().wait()', 'pipe:0']
        started = []
        spawn = subprocess.Popen

        def record(*args, **kwargs):
            process = spawn(*args, **kwargs)
            started.append(process)
            return process

        try:
            with observed_pipe() as descriptors, patch.object(FUSION.camera_decode, 'command', return_value=command), \
                    patch.object(FUSION.select, 'select', side_effect=failure), \
                    patch.object(subprocess, 'Popen', side_effect=record):
                with self.assertRaises(OSError) as actual:
                    FUSION.trial(Path('unused.h264'), False)
                self.assertIs(actual.exception, failure)
                self.assertEqual(len(started), 1)
                self.assertIsNotNone(started[0].poll())
                self.assertTrue(started[0].stdout.closed)
                self.assertTrue(started[0].stderr.closed)
                self.assertEqual([fd for fd in descriptors if descriptor_open(fd)], [])
        finally:
            for process in started:
                if process.poll() is None:
                    process.kill()
                    process.wait()
                process.stdout.close()
                process.stderr.close()


if __name__ == '__main__':
    unittest.main()
