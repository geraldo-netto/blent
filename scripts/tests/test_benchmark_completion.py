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


    def assert_route_evidence(self, driver, args):
        before = 'UsbFfs tcp:21 tcp:22\n'
        after = 'UsbFfs tcp:25 tcp:26\n'
        with patch.object(driver.Device, 'require_foreground'), \
                patch.object(driver.Device, 'capture', side_effect=[before, after]) as capture:
            driver.run(args)
        self.assertEqual((args.output / 'routes-before.txt').read_text(), before)
        self.assertEqual((args.output / 'routes-after.txt').read_text(), after)
        self.assertEqual(capture.call_args_list, [call('reverse', '--list'), call('reverse', '--list')])

    def test_t2441_shared_usb_keeps_changed_inventory_as_evidence(self):
        driver = module('shared-usb')
        with tempfile.TemporaryDirectory() as directory:
            args = SimpleNamespace(output=Path(directory) / 'output', serial='fixture', repeats=2)
            with patch.object(driver, 'one', side_effect=['f0', 's0', 's1', 'f1']) as replay, \
                    patch.object(driver.workers, 'verify_pair') as verify:
                self.assert_route_evidence(driver, args)
            self.assertEqual([entry.args[-2:] for entry in replay.call_args_list],
                             [(0, 'fifo'), (0, 'shared'), (1, 'shared'), (1, 'fifo')])
            self.assertEqual(verify.call_args_list, [call(['f0', 's0']), call(['s1', 'f1'])])

    def test_t2441_thread_ramp_keeps_changed_inventory_as_evidence(self):
        driver = module('thread-ramp-encoder')
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / 'source.raw'
            source.write_bytes(bytes(6))
            args = SimpleNamespace(output=root / 'output', serial='fixture', source=source,
                                   ffmpeg=root / 'ffmpeg', policies=root / 'policies.json')
            with patch.object(driver, 'META', dict(width=2, height=2, fps=1, frames=1)), \
                    patch.object(driver.C, 'order', return_value=[(0, 4)]), \
                    patch.object(driver.C, 'metadata', return_value={}), \
                    patch.object(driver.owned, 'output', return_value=b'fixture'), \
                    patch.object(driver, 'trial') as replay:
                self.assert_route_evidence(driver, args)
            self.assertEqual([entry.args[-2:] for entry in replay.call_args_list], [(0, 4)])


if __name__ == '__main__':
    unittest.main()
