"""T386: benchmark provenance must describe the trials actually requested."""
import base64
import hashlib
import json
from pathlib import Path
import tempfile
from types import SimpleNamespace
import unittest
import sys
import xml.etree.ElementTree as ET
from unittest.mock import patch

PATH = Path(__file__).resolve().parents[1] / 'benchmarks/decoder_device.py'
sys.path.insert(0, str(PATH.parent))
import android_project as project
import decoder_device as BENCH


class DecoderBenchmarkTests(unittest.TestCase):
    def test_t1743_experimental_reader_is_replay_owned_and_not_a_production_source(self):
        self.assertFalse((project.SOURCE / 'ChannelPacketReader.kt').exists())
        source = project.ROOT / 'scripts/benchmarks/android-decoder/input/ChannelPacketReader.kt'
        with tempfile.TemporaryDirectory() as directory:
            args = SimpleNamespace(directory=Path(directory) / 'replay', revision=None,
                                   package='com.blent.decoderbench.candidate')
            output = project.prepare(args.directory, args.package, args.revision)
            self.assertEqual((output / 'app/src/main/java/ChannelPacketReader.kt').read_bytes(), source.read_bytes())
            self.assertFalse((output / 'originals/ChannelPacketReader.kt').exists())

    def test_t1747_replay_format_policies_are_not_production_sources(self):
        with tempfile.TemporaryDirectory() as directory:
            output = project.prepare(Path(directory) / 'replay', 'com.blent.decoderbench.candidate')
            for name in ['ReplayDecoderConfiguration.kt', 'ReplayProfiles.kt']:
                self.assertFalse((project.SOURCE / name).exists())
                expected = project.ROOT / 'scripts/benchmarks/android-decoder/experiments' / name
                self.assertEqual((output / 'app/src/main/java' / name).read_bytes(), expected.read_bytes())

    def test_t1749_callback_implementation_is_replay_owned(self):
        with tempfile.TemporaryDirectory() as directory:
            output = project.prepare(Path(directory) / 'replay', 'com.blent.decoderbench.candidate')
            for name in ['CallbackDecoder.kt', 'DecoderMailbox.kt']:
                self.assertFalse((project.SOURCE / name).exists())
                expected = project.ROOT / 'scripts/benchmarks/android-decoder/experiments' / name
                self.assertEqual((output / 'app/src/main/java' / name).read_bytes(), expected.read_bytes())

    def test_t1750_direct_input_is_a_replay_adapter(self):
        self.assertNotIn('fun feedDirect(', (project.SOURCE / 'DecoderSession.kt').read_text())
        with tempfile.TemporaryDirectory() as directory:
            output = project.prepare(Path(directory) / 'replay', 'com.blent.decoderbench.candidate')
            expected = project.ROOT / 'scripts/benchmarks/android-decoder/experiments/DirectReplayInput.kt'
            self.assertEqual((output / 'app/src/main/java/DirectReplayInput.kt').read_bytes(), expected.read_bytes())

    def test_t1751_latest_output_policy_is_replay_owned(self):
        self.assertFalse((project.SOURCE / 'DecodedOutputDrainer.kt').exists())
        with tempfile.TemporaryDirectory() as directory:
            output = project.prepare(Path(directory) / 'replay', 'com.blent.decoderbench.candidate')
            for name in ['DecodedOutputDrainer.kt', 'ReplayOutput.kt']:
                expected = project.ROOT / 'scripts/benchmarks/android-decoder/experiments' / name
                self.assertEqual((output / 'app/src/main/java' / name).read_bytes(), expected.read_bytes())

    def test_t1746_generated_replay_includes_exact_decoder_eligibility_contract(self):
        with tempfile.TemporaryDirectory() as directory:
            args = SimpleNamespace(directory=Path(directory) / 'replay', revision=None,
                                   package='com.blent.decoderbench.candidate')
            output = project.prepare(args.directory, args.package, args.revision)
            source = (project.SOURCE / 'DecoderEligibility.kt').read_bytes()
            for folder in ['originals', 'app/src/main/java']:
                self.assertEqual((output / folder / 'DecoderEligibility.kt').read_bytes(), source)

    def test_t1644_missing_current_dependency_rejects_old_snapshot(self):
        source = project.source
        with tempfile.TemporaryDirectory() as directory:
            args = SimpleNamespace(directory=Path(directory) / 'replay', revision=None,
                                   package='com.blent.decoderbench.candidate')
            with patch.object(project, 'source', side_effect=lambda name, revision:
                              None if name == 'CodecLifetime.kt' else source(name, revision)):
                with self.assertRaisesRegex(ValueError, 'CodecLifetime'):
                    project.prepare(args.directory, args.package, args.revision)

    def test_t569_generated_replay_preserves_json_number_dependency(self):
        with tempfile.TemporaryDirectory() as directory:
            args = SimpleNamespace(directory=Path(directory) / 'replay', revision=None,
                                   package='com.blent.decoderbench.candidate')
            output = project.prepare(args.directory, args.package, args.revision)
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
        with tempfile.TemporaryDirectory() as directory:
            output = project.prepare(Path(directory) / 'replay', 'com.blent.decoderbench.candidate')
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
        with tempfile.TemporaryDirectory() as directory:
            args = SimpleNamespace(directory=Path(directory) / 'replay', revision=None,
                                   package='com.blent.decoderbench.candidate')
            output = project.prepare(args.directory, args.package, args.revision)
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

    def test_t2407_apk_provenance_hashes_the_file_without_reading_it_whole(self):
        for size in (0, 7, 3 * 1024 * 1024 + 17):
            with self.subTest(bytes=size), tempfile.TemporaryDirectory() as name:
                directory = Path(name)
                content = (bytes(range(256)) * (size // 256 + 1))[:size]
                apk = directory / 'probe.apk'
                apk.write_bytes(content)
                with patch.object(Path, 'read_bytes', side_effect=AssertionError('whole APK read')):
                    self.assertEqual(project.provenance(directory, 'provenance.json', {}, apk), apk)
                metadata = json.loads((directory / 'provenance.json').read_text())
                self.assertEqual(metadata['apk_sha256'], hashlib.sha256(content).hexdigest())

    def test_t2476_required_decoder_measurement_hooks_are_exactly_once(self):
        hooks = [
            ('VideoTiming.kt', 'timing release', 'fun noteReleased(seq: Int, expectedEpoch: Epoch = epoch) {'),
            ('VideoTiming.kt', 'timing cache', 'if (cached >= 0 && valid[cached] && arrivalSeq[cached] == seq) return cached'),
            ('DecoderSession.kt', 'render callback', 'codec.setOnFrameRenderedListener({ _, presentationTimeUs, _ ->'),
            ('DecoderSession.kt', 'discard callback', '{ discardedCount.incrementAndGet() }'),
            ('DecoderSession.kt', 'dequeueOutputBuffer', 'codec.dequeueOutputBuffer('),
            ('CodecInputAccess.kt', 'dequeueInputBuffer', 'codec.dequeueInputBuffer('),
        ]
        for name, description, anchor in hooks:
            for replacement in ('changed', anchor + '\n' + anchor):
                with self.subTest(hook=description, occurrences=replacement.count(anchor)):
                    self.assert_instrumentation_rejected(name, anchor, replacement, description)

    def assert_instrumentation_rejected(self, name, anchor, replacement, description):
        source = project.source
        original = source(name, None)
        self.assertEqual(original.count(anchor), 1)
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory) / 'replay'
            with patch.object(project, 'source', side_effect=lambda filename, revision:
                              original.replace(anchor, replacement) if filename == name else source(filename, revision)):
                with self.assertRaisesRegex(ValueError, description):
                    project.prepare(output, 'com.blent.decoderbench.candidate')
            self.assertFalse((output / 'app/build').exists())
            self.assertFalse((output / 'provenance.json').exists())

    def test_t386_selected_variants_match_provenance_and_trials(self):
        with tempfile.TemporaryDirectory() as directory:
            selected = [('candidate', 'callback-unhinted')]
            fixtures = {scene: Path(directory) / f'{scene}.bin' for scene in ('motion', 'static')}
            args = SimpleNamespace(output=Path(directory) / 'run', serial='test-device',
                                   seconds=30, warmup=5, trials=1, variants=selected, **fixtures)
            with patch.object(BENCH.Device, 'fingerprint', return_value='test fingerprint'), \
                    patch.object(BENCH.Device, 'version', return_value='test adb'), \
                    patch.object(BENCH, 'trial') as trial:
                BENCH.run(args)
            metadata = json.loads((args.output / 'metadata.json').read_text())
            self.assertEqual(metadata['variants'], [list(item) for item in selected])
            self.assertEqual(trial.call_count, 4)
            self.assertEqual({call.args[1:3] for call in trial.call_args_list}, set(selected))
            self.assertEqual([(call.args[3], call.kwargs['fixture']) for call in trial.call_args_list],
                             [(scene, fixtures[scene]) for scene in ('motion', 'motion', 'static', 'static')])


if __name__ == '__main__':
    unittest.main()
