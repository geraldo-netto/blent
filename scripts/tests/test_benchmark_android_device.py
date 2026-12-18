"""T2433: bind each Android JSON observation to the caller's original deadline."""
import subprocess
from pathlib import Path
import sys
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'benchmarks'))
import android_device as android


class AndroidDeviceDeadlineTests(unittest.TestCase):
    def setUp(self):
        self.now = 0.0
        self.sleeps = []
        self.device = android.Device('fixture')
        for attribute, callback in [('monotonic', lambda: self.now), ('sleep', self.sleep)]:
            timing = patch.object(android.time, attribute, side_effect=callback)
            timing.start()
            self.addCleanup(timing.stop)

    def sleep(self, delay):
        self.sleeps.append(delay)
        self.now += delay

    def wait(self, **options):
        return self.device.wait_json('fixture.package', 'files/result.json', seconds=1, interval=.5,
                                     message='fixture result deadline', **options)

    def result_after(self, delay, *, status=0):
        def read(*parts, **options):
            self.now += delay
            return subprocess.CompletedProcess(parts, status, b'{"ok": true}', b'')
        return read

    def test_t2433_response_just_before_deadline_uses_only_remaining_budget(self):
        with patch.object(self.device, 'run', side_effect=self.result_after(.99)) as run:
            self.assertEqual(self.wait(), {'ok': True})
        self.assertEqual(run.call_args.kwargs['timeout'], 1)
        self.assertEqual(self.sleeps, [])

    def test_t2433_a_response_after_the_deadline_cannot_be_accepted(self):
        for delay in (1, 1.01):
            with self.subTest(delay=delay):
                self.now = 0
                with patch.object(self.device, 'run', side_effect=self.result_after(delay)):
                    with self.assertRaisesRegex(TimeoutError, 'fixture result deadline'):
                        self.wait()
        self.assertEqual(self.sleeps, [])

    def test_t2433_wait_clamps_sleep_to_the_deadline_after_a_missing_result(self):
        with patch.object(self.device, 'run', side_effect=self.result_after(.875, status=1)) as run:
            with self.assertRaisesRegex(TimeoutError, 'fixture result deadline'):
                self.wait()
        self.assertEqual(self.sleeps, [.125])
        self.assertEqual(self.now, 1)
        run.assert_called_once()

    def test_t2433_unlimited_command_inherits_the_observation_budget(self):
        self.device.timeout = None
        with patch.object(self.device, 'run', side_effect=self.result_after(.99)) as run:
            self.assertEqual(self.wait(timeout=None), {'ok': True})
        self.assertEqual(run.call_args.kwargs['timeout'], 1)

    def test_t2433_explicit_zero_command_timeout_stays_zero(self):
        failure = subprocess.TimeoutExpired(['adb', 'shell'], 0)
        with patch.object(self.device, 'run', side_effect=failure) as run:
            with self.assertRaises(subprocess.TimeoutExpired):
                self.wait(timeout=0)
        self.assertEqual(run.call_args.kwargs['timeout'], 0)

    def test_t2433_transport_timeout_keeps_the_original_command_failure(self):
        failure = subprocess.TimeoutExpired(['adb', 'shell'], .25, stderr=b'fixture timeout')
        with patch.object(self.device, 'run', side_effect=failure) as run:
            with self.assertRaises(subprocess.TimeoutExpired) as caught:
                self.wait(timeout=.25)
        self.assertIs(caught.exception, failure)
        self.assertEqual(run.call_args.kwargs['timeout'], .25)
        self.assertEqual(self.sleeps, [])

    def test_t2433_elapsed_validation_does_not_accept_a_result(self):
        def accepts(_result):
            self.now += .5
            return True

        with patch.object(self.device, 'run', side_effect=self.result_after(.7)):
            with self.assertRaisesRegex(TimeoutError, 'fixture result deadline'):
                self.wait(accepts=accepts)
        self.assertEqual(self.sleeps, [])
