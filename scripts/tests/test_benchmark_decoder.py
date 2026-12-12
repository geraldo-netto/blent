"""T386: benchmark provenance must describe the trials actually requested."""
import importlib.util
import base64
import json
from pathlib import Path
import tempfile
from types import SimpleNamespace
import unittest
import xml.etree.ElementTree as ET
from unittest.mock import patch

PATH = Path(__file__).resolve().parents[1] / 'benchmarks/decoder-device.py'
SPEC = importlib.util.spec_from_file_location('decoder_device', PATH)
BENCH = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(BENCH)


class DecoderBenchmarkTests(unittest.TestCase):
    def test_t1743_experimental_reader_is_replay_owned_and_not_a_production_source(self):
        spec = importlib.util.spec_from_file_location('decoder_project', PATH.with_name('decoder-project.py'))
        project = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(project)
        self.assertFalse((project.SOURCE / 'ChannelPacketReader.kt').exists())
        source = project.ROOT / 'scripts/benchmarks/android-decoder/input/ChannelPacketReader.kt'
        with tempfile.TemporaryDirectory() as directory:
            args = SimpleNamespace(directory=Path(directory) / 'replay', revision=None,
                                   package='com.blent.decoderbench.candidate')
            output = project.prepare(args)
            self.assertEqual((output / 'app/src/main/java/ChannelPacketReader.kt').read_bytes(), source.read_bytes())
            self.assertFalse((output / 'originals/ChannelPacketReader.kt').exists())

    def test_t1747_replay_format_policies_are_not_production_sources(self):
        spec = importlib.util.spec_from_file_location('decoder_project', PATH.with_name('decoder-project.py'))
        project = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(project)
        with tempfile.TemporaryDirectory() as directory:
            output = project.prepare(SimpleNamespace(directory=Path(directory) / 'replay', revision=None,
                package='com.blent.decoderbench.candidate'))
            for name in ['ReplayDecoderConfiguration.kt', 'ReplayProfiles.kt']:
                self.assertFalse((project.SOURCE / name).exists())
                expected = project.ROOT / 'scripts/benchmarks/android-decoder/experiments' / name
                self.assertEqual((output / 'app/src/main/java' / name).read_bytes(), expected.read_bytes())

    def test_t1749_callback_implementation_is_replay_owned(self):
        spec = importlib.util.spec_from_file_location('decoder_project', PATH.with_name('decoder-project.py'))
        project = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(project)
        with tempfile.TemporaryDirectory() as directory:
            output = project.prepare(SimpleNamespace(directory=Path(directory) / 'replay', revision=None,
                package='com.blent.decoderbench.candidate'))
            for name in ['CallbackDecoder.kt', 'DecoderMailbox.kt']:
                self.assertFalse((project.SOURCE / name).exists())
                expected = project.ROOT / 'scripts/benchmarks/android-decoder/experiments' / name
                self.assertEqual((output / 'app/src/main/java' / name).read_bytes(), expected.read_bytes())

    def test_t1750_direct_input_is_a_replay_adapter(self):
        spec = importlib.util.spec_from_file_location('decoder_project', PATH.with_name('decoder-project.py'))
        project = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(project)
        self.assertNotIn('fun feedDirect(', (project.SOURCE / 'DecoderSession.kt').read_text())
        with tempfile.TemporaryDirectory() as directory:
            output = project.prepare(SimpleNamespace(directory=Path(directory) / 'replay', revision=None,
                package='com.blent.decoderbench.candidate'))
            expected = project.ROOT / 'scripts/benchmarks/android-decoder/experiments/DirectReplayInput.kt'
            self.assertEqual((output / 'app/src/main/java/DirectReplayInput.kt').read_bytes(), expected.read_bytes())

    def test_t1751_latest_output_policy_is_replay_owned(self):
        spec = importlib.util.spec_from_file_location('decoder_project', PATH.with_name('decoder-project.py'))
        project = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(project)
        self.assertFalse((project.SOURCE / 'DecodedOutputDrainer.kt').exists())
        with tempfile.TemporaryDirectory() as directory:
            output = project.prepare(SimpleNamespace(directory=Path(directory) / 'replay', revision=None,
                package='com.blent.decoderbench.candidate'))
            for name in ['DecodedOutputDrainer.kt', 'ReplayOutput.kt']:
                expected = project.ROOT / 'scripts/benchmarks/android-decoder/experiments' / name
                self.assertEqual((output / 'app/src/main/java' / name).read_bytes(), expected.read_bytes())

    def test_t1746_generated_replay_includes_exact_decoder_eligibility_contract(self):
        spec = importlib.util.spec_from_file_location('decoder_project', PATH.with_name('decoder-project.py'))
        project = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(project)
        with tempfile.TemporaryDirectory() as directory:
            args = SimpleNamespace(directory=Path(directory) / 'replay', revision=None,
                                   package='com.blent.decoderbench.candidate')
            output = project.prepare(args)
            source = (project.SOURCE / 'DecoderEligibility.kt').read_bytes()
            for folder in ['originals', 'app/src/main/java']:
                self.assertEqual((output / folder / 'DecoderEligibility.kt').read_bytes(), source)

    def test_t1644_missing_current_dependency_rejects_old_snapshot(self):
        spec = importlib.util.spec_from_file_location('decoder_project', PATH.with_name('decoder-project.py'))
        project = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(project)
        source = project.source
        with tempfile.TemporaryDirectory() as directory:
            args = SimpleNamespace(directory=Path(directory) / 'replay', revision=None,
                                   package='com.blent.decoderbench.candidate')
            with patch.object(project, 'source', side_effect=lambda name, revision:
                              None if name == 'CodecLifetime.kt' else source(name, revision)):
                with self.assertRaisesRegex(ValueError, 'CodecLifetime'):
                    project.prepare(args)

    def test_t569_generated_replay_preserves_json_number_dependency(self):
        path = PATH.with_name('decoder-project.py')
        spec = importlib.util.spec_from_file_location('decoder_project', path)
        project = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(project)
        with tempfile.TemporaryDirectory() as directory:
            args = SimpleNamespace(directory=Path(directory) / 'replay', revision=None,
                                   package='com.blent.decoderbench.candidate')
            output = project.prepare(args)
            dependency = (project.SOURCE / 'JsonNumbers.kt').read_bytes()
            for folder in ['originals', 'app/src/main/java']:
                generated = output / folder / 'JsonNumbers.kt'
                self.assertTrue(generated.exists(), 'T569: replay must include JsonNumbers.kt')
                self.assertEqual(generated.read_bytes(), dependency)

    def test_t479_selection_reaches_replay_as_exact_bounded_request(self):
        selection = json.loads((PATH.parents[2] / 'testdata/decoder-selection.json').read_text())
        args = BENCH.selection_args(SimpleNamespace(selection=selection))
        self.assertEqual(args[:2], ['--es', 'selection'])
        self.assertEqual(json.loads(base64.b64decode(args[2])), selection)
        self.assertEqual(BENCH.selection_args(SimpleNamespace()), [])

    def test_t460_replay_can_remain_visible_over_the_same_keyguard_as_blent(self):
        path = PATH.with_name('decoder-project.py')
        spec = importlib.util.spec_from_file_location('decoder_project', path)
        project = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(project)
        android = '{http://schemas.android.com/apk/res/android}'
        production = ET.parse(project.ROOT / 'android/app/src/main/AndroidManifest.xml')
        activity = next(a for a in production.findall('./application/activity')
                        if a.get(android + 'name') == '.MainActivity')
        replay = ET.fromstring(project.MANIFEST).find('./application/activity')
        for attribute in ['showWhenLocked', 'turnScreenOn']:
            self.assertEqual(activity.get(android + attribute), 'true')
            self.assertEqual(replay.get(android + attribute), activity.get(android + attribute),
                             'T460: keyguard must not retire the benchmark Surface at launch')
        self.assertEqual(replay.get(android + 'permission'), 'android.permission.DUMP')

    def test_t803_render_receipts_preserve_current_identity_and_reject_old_api(self):
        spec = importlib.util.spec_from_file_location('decoder_project', PATH.with_name('decoder-project.py'))
        project = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(project)
        with tempfile.TemporaryDirectory() as directory:
            output = project.prepare(SimpleNamespace(directory=Path(directory) / 'replay', revision=None,
                package='com.blent.decoderbench.candidate'))
            replay = output / 'app/src/main/java/UsbReplay.kt'
            self.assertIn('override fun rendered(receipt: RenderAcknowledgement)', replay.read_text())
            self.assertIn('if (!receipt.current()) return', replay.read_text())
            original = output / 'originals/DecoderSession.kt'
            original.write_text(original.read_text().replace('fun rendered(receipt: RenderAcknowledgement)',
                'fun rendered(sequence: Int, decodeMicros: Int)'))
            with self.assertRaisesRegex(ValueError, 'render acknowledgement'):
                project.copy_replay_sources(output)
            self.assertIn('if (!receipt.current()) return', replay.read_text())

    def test_t458_generated_replay_includes_current_decoder_dependencies(self):
        path = PATH.with_name('decoder-project.py')
        spec = importlib.util.spec_from_file_location('decoder_project', path)
        project = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(project)
        with tempfile.TemporaryDirectory() as directory:
            args = SimpleNamespace(directory=Path(directory) / 'replay', revision=None,
                                   package='com.blent.decoderbench.candidate')
            output = project.prepare(args)
            self.assertEqual((output / 'app/src/main/java/VideoCodec.kt').read_text(),
                             (project.SOURCE / 'VideoCodec.kt').read_text())
            self.assertIn('org.jetbrains.kotlinx:kotlinx-coroutines-android:1.7.3',
                          (output / 'app/build.gradle.kts').read_text())
            for name in ['MediaProfiles.kt', 'MediaInventory.kt', 'DecoderSelection.kt', 'VideoContract.kt',
                         'VideoProfiles.kt', 'DecoderCapabilities.kt', 'NativeQueryLane.kt', 'GenerationFence.kt', 'DecoderSelectionJson.kt',
                         'DecoderSelectionAndroid.kt']:
                self.assertEqual((output / 'app/src/main/java' / name).read_text(),
                                 (project.SOURCE / name).read_text(), 'T478: missing production negotiation dependency')
            self.assertIn('DecoderSelectionJson.read(selection)',
                          (output / 'app/src/main/java/ProfileBridge.kt').read_text(), 'T822: replay must use JSON adapter')
            probe = output / 'app/src/main/java/NegotiatedInventory.kt'
            self.assertTrue(probe.exists())
            self.assertIn('MediaInventory.kt', project.SHARED)
            self.assertIn('object VideoWire', (output / 'app/src/main/java/VideoContract.kt').read_text())

    def test_t386_selected_variants_match_provenance_and_trials(self):
        with tempfile.TemporaryDirectory() as directory:
            selected = [('candidate', 'callback-unhinted')]
            args = SimpleNamespace(output=Path(directory) / 'run', serial='test-device',
                                   seconds=30, warmup=5, trials=1, variants=selected)
            with patch.object(BENCH.Device, 'fingerprint', return_value='test fingerprint'), \
                    patch.object(BENCH.Device, 'version', return_value='test adb'), \
                    patch.object(BENCH, 'trial') as trial:
                BENCH.run(args)
            metadata = json.loads((args.output / 'metadata.json').read_text())
            self.assertEqual(metadata['variants'], [list(item) for item in selected])
            self.assertEqual(trial.call_count, 4)
            self.assertEqual({call.args[1:3] for call in trial.call_args_list}, set(selected))


if __name__ == '__main__':
    unittest.main()
