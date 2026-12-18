"""T399: reject misleading replay provenance before any visual workload."""
import base64
import sys
from contextlib import nullcontext
import json
from pathlib import Path
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'benchmarks'))
import decoder_plan as BENCH


class DecoderPlanTests(unittest.TestCase):
    def rejected(self, rate, installed):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            plan = root / 'plan.json'
            plan.write_text(json.dumps([dict(scene='motion', fixture='clip.bin', profile='legacy', rate=rate,
                                             trial=0, seconds=20, warmup=5)]))
            provenance = root / 'provenance.json'
            provenance.write_text(json.dumps(dict(package='com.blent.decoderbench.candidate', apk_sha256='a' * 64)))
            args = SimpleNamespace(plan=plan, provenance=provenance, output=root / 'output', serial='device')
            responses = ['fingerprint', 'package:/data/app/replay/base.apk\n', installed + '  /data/app/replay/base.apk\n']
            with patch.object(BENCH.Device, 'capture', side_effect=responses), patch.object(BENCH.DEVICE, 'trial') as trial:
                with self.assertRaises(ValueError):
                    BENCH.run(args, lambda _: nullcontext())
                trial.assert_not_called()

    def test_t399_invalid_burst_or_profile_cannot_mislabel_measurement(self):
        row = dict(scene='motion', fixture='clip.bin', profile='legacy', rate=60, trial=0, seconds=10, warmup=2)
        for update in [dict(burst=1.5), dict(burst=True), dict(profile='typo-profile')]:
            with self.subTest(update=update), self.assertRaises(ValueError):
                BENCH.validate([dict(row, **update)])

    def test_t2456_scene_labels_leave_trial_inputs_and_output_unchanged(self):
        for scene in ('output', 'serial', 'seconds', 'warmup', 'burst', 'selection', 'text-2'):
            with self.subTest(scene=scene), tempfile.TemporaryDirectory() as directory:
                self.assert_valid_scene_trial(Path(directory), scene)

    def assert_valid_scene_trial(self, root, scene):
        args = SimpleNamespace(plan=root / 'plan.json', provenance=root / 'provenance.json',
                               output=root / 'run', serial='test-serial')
        fixture = root / 'clip.bin'
        fixture.write_bytes(b'fixture')
        selection = {'tier': 'sample'}
        row = dict(scene=scene, fixture=fixture.name, profile='legacy', rate=60,
                   trial=0, seconds=17, warmup=3, burst=2, selection=selection)
        args.plan.write_text(json.dumps([row]))
        args.provenance.write_text(json.dumps(dict(package='com.blent.decoderbench.candidate', apk_sha256='a' * 64)))
        expected_folder = args.output / f'{scene}-60-0-candidate-legacy'
        reply = dict(completed=True, run_id='test-run', fixture_sha256='fixture-digest', profile='legacy',
                     send_fps=60, seconds=17, warmup=3, burst=2, selection=selection, stats={'rendered': 1}, sent=1)
        with patch.object(BENCH, 'Device') as device_constructor, \
                patch.object(BENCH.DEVICE, 'Device', device_constructor), \
                patch.object(BENCH.DEVICE, 'remote_trial', return_value=nullcontext(('test-run', 'files/test-run'))):
            device = device_constructor.return_value
            device.fingerprint.return_value = 'fixture'
            device.apk_sha256.return_value = 'a' * 64
            device.wait_json.return_value = reply
            device.upload.return_value = 'fixture-digest'
            device.battery.return_value = device.thermal.return_value = device.capture.return_value = ''
            BENCH.run(args, lambda _: nullcontext())
        for invocation in device_constructor.call_args_list:
            self.assertEqual(invocation.args, (args.serial,))
        device.upload.assert_called_once_with('com.blent.decoderbench.candidate', fixture, 'files/test-run/stream.bin')
        device.launch.assert_called_once()
        launch = device.launch.call_args.args
        self.assertEqual(launch[0], expected_folder)
        self.assertEqual(launch[11:23], ('--ei', 'rate', '60', '--ei', 'seconds', '17',
                                         '--ei', 'warmup', '3', '--ei', 'burst', '2'))
        self.assertEqual(launch[-3:-1], ('--es', 'selection'))
        self.assertEqual(json.loads(base64.b64decode(launch[-1])), selection)
        self.assertTrue((expected_folder / 'result.json').is_file())

    def test_t399_wrong_installed_apk_cannot_claim_provenance(self):
        self.rejected(60, 'b' * 64)

    def test_t399_out_of_range_rate_cannot_be_silently_clamped(self):
        self.rejected(120, 'a' * 64)


if __name__ == '__main__':
    unittest.main()
