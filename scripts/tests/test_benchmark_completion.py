"""T485: successful measurements cannot take focus from the user's next app."""
from contextlib import nullcontext
import importlib.util
import json
from pathlib import Path
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import call, patch


DIRECTORY = Path(__file__).resolve().parents[1] / 'benchmarks'
sys.path.insert(0, str(DIRECTORY))

import profile_usb_wire as wire
import shared_usb


def module(name):
    spec = importlib.util.spec_from_file_location(name, DIRECTORY / (name + '.py'))
    result = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(result)
    return result


class CompletionTests(unittest.TestCase):
    def assert_no_relaunch(self, capture):
        targets = [call.args for call in capture.call_args_list
                   if 'io.github.geraldo_netto.blent/com.blent.MainActivity' in call.args]
        self.assertEqual(targets, [], 'T485: completion relaunched Blent over the next app')

    def test_t485_decoder_matrix_completion_does_not_choose_foreground_app(self):
        device = module('decoder_device')
        with tempfile.TemporaryDirectory() as directory:
            args = SimpleNamespace(output=Path(directory) / 'output', serial='fixture', seconds=1,
                                   warmup=0, trials=1, variants=[('candidate', 'legacy')],
                                   motion=Path(directory) / 'motion.bin', static=Path(directory) / 'static.bin')
            with patch.object(device.Device, 'capture', return_value='fixture') as capture, \
                    patch.object(device, 'trial'), patch.object(device.Device, 'version', return_value='adb'):
                device.run(args)
            self.assert_no_relaunch(capture)

    def test_t485_explicit_plan_completion_does_not_choose_foreground_app(self):
        plan = module('decoder_plan')
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / 'plan.json').write_text(json.dumps([dict(scene='motion', fixture='clip.bin',
                profile='legacy', rate=60, trial=0, seconds=1, warmup=0)]))
            (root / 'provenance.json').write_text(json.dumps(dict(package='com.blent.decoderbench.candidate')))
            args = SimpleNamespace(plan=root / 'plan.json', provenance=root / 'provenance.json',
                                   output=root / 'output', serial='fixture')
            with patch.object(plan, 'verify_apk'), patch.object(plan.DEVICE, 'trial'), \
                    patch.object(plan.Device, 'capture', return_value='fixture') as capture:
                plan.run(args, lambda _: nullcontext())
            self.assert_no_relaunch(capture)

    def test_t485_usb_completion_does_not_choose_foreground_app(self):
        driver = module('profile-usb')
        result = dict(phases=[dict(frames=[0, 1])], acknowledgements=[dict(sequence=1), dict(sequence=2)])
        route = 'UsbFfs tcp:45678 tcp:45678'
        route_snapshots = iter(['', route, ''])
        acks = SimpleNamespace(rows=result['acknowledgements'], ready=[], failure=None)

        def reply(*arguments):
            if arguments == ('reverse', '--list'):
                return next(route_snapshots)
            if arguments[:3] == ('shell', 'am', 'start'):
                return 'Status: ok'
            return 'fixture'

        with tempfile.TemporaryDirectory() as directory:
            args = SimpleNamespace(output=Path(directory), serial='fixture')
            choice = shared_usb.CHOICE
            row = dict(scene='motion', rate=60, encoder='libx264', selection=dict(decoder_selection=choice))
            with patch.object(driver.Device, 'require_foreground'), \
                    patch.object(driver, 'stream', return_value=result), \
                    patch.object(wire.socket, 'socket') as socket, \
                    patch.object(wire, 'read_acknowledgements', return_value=nullcontext(acks)), \
                    patch.object(driver.Device, 'capture', side_effect=reply) as capture, \
                    patch.object(driver.Device, 'run'), patch.object(driver.DEVICE, 'logs'):
                listener = socket.return_value.__enter__.return_value
                listener.getsockname.return_value = ('127.0.0.1', 45678)
                listener.accept.return_value = (listener, None)
                driver.trial(args, row, dict(width=1280, height=800, fps=60), {}, 0)
            self.assert_no_relaunch(capture)
            self.assertIn(call('reverse', '--remove', 'tcp:45678'), capture.call_args_list)


if __name__ == '__main__':
    unittest.main()
