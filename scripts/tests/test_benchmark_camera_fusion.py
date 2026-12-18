"""Fault and evidence checks for the local camera fusion pipe replay."""
from contextlib import contextmanager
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
