"""Codec fixture and measurement regressions."""
import hashlib
from contextlib import nullcontext, redirect_stdout
import io
import json
from pathlib import Path
import struct
import sys
import tempfile
import unittest
from unittest.mock import patch

from test_benchmark_codec_artifacts import ARTIFACTS, FIXTURES, HOST, MATCH, fixture, load
import codec_fixtures


class CodecDeliveryTests(unittest.TestCase):
    def test_t2325_late_failure_preserves_destination_and_retry(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'fixture'
            meta = dict(width=16, height=16, fps=30, frames=2)
            with self.assertRaises(ValueError):
                FIXTURES.write_fixture(path, 'video/avc', meta, b'cfg', [b'good', bytes(8388609)])
            self.assertFalse(path.exists())
            FIXTURES.write_fixture(path, 'video/avc', meta, b'cfg', [b'a', b'b'])
            saved = path.read_bytes()
            with self.assertRaises(FileExistsError):
                FIXTURES.write_fixture(path, 'video/avc', meta, b'cfg', [b'x', b'y'])
            self.assertEqual(path.read_bytes(), saved)

    def test_t2326_writer_agrees_with_replay_bounds(self):
        meta = dict(width=16, height=8192, fps=90, frames=1)
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'fixture'
            for key, value in [('width', 15), ('height', 8193), ('fps', 91), ('frames', 601)]:
                with self.subTest(key=key), self.assertRaises(ValueError):
                    FIXTURES.write_fixture(path, 'video/avc', dict(meta, **{key: value}), b'cfg', [b'f'] * (601 if key == 'frames' else 1))
            for mime, config, frames in [('bogus', b'cfg', [b'f']), ('video/hevc', b'', [b'f']),
                                         ('video/av01', b'', [b'']), ('video/avc', b'cfg', [bytes(8388608)]*8)]:
                with self.subTest(mime=mime), self.assertRaises(ValueError):
                    FIXTURES.write_fixture(path, mime, dict(meta, frames=len(frames)), config, frames)
            FIXTURES.write_fixture(path, 'video/x-vnd.on2.vp9', meta, b'', [b'f'])
            self.assertTrue(path.is_file())

    def test_t2328_incomplete_nonfinite_and_unproven_lossless_metrics_fail(self):
        names = ('all', 'luma', 'text_crop')
        valid = dict(psnr_db=dict.fromkeys(names, 40))
        for bad in [{}, {'all': 40}, dict.fromkeys(names, float('nan')), dict.fromkeys(names, None)]:
            for candidate, reference in [(dict(psnr_db=bad), valid), (valid, dict(psnr_db=bad))]:
                with self.subTest(bad=bad), self.assertRaises(ValueError):
                    MATCH.acceptable(candidate, reference, 0)
        lossless = dict(psnr_db=dict.fromkeys(names), mse=dict.fromkeys(names, 0))
        self.assertTrue(MATCH.acceptable(lossless, valid, 0))
        self.assertFalse(MATCH.acceptable(valid, lossless, 0))

    def test_t2329_clipped_text_samples_count_only_visible_pixels(self):
        for width, height in [(22, 60), (640, 760), (4, 4)]:
            with self.subTest(width=width), tempfile.TemporaryDirectory() as directory:
                pixels = width * height * 3 // 2
                raw, decoded = [Path(directory) / n for n in ('raw', 'decoded')]
                raw.write_bytes(bytes(pixels))
                decoded.write_bytes(bytes([7]) * pixels)
                meta = dict(width=width, height=height, frames=1)
                if width == 4:
                    with self.assertRaisesRegex(ValueError, 'crop'):
                        HOST.quality(raw, decoded, meta)
                else:
                    self.assertEqual(HOST.quality(raw, decoded, meta)['mse']['text_crop'], 49)

    def test_t2347_profile_checks_source_and_encoded_fixture_provenance(self):
        profiles = load('codec-profiles')
        for change in ('before', 'encode', 'inspect', 'elementary'):
            with self.subTest(change=change), tempfile.TemporaryDirectory() as directory:
                args, meta, scene, _, _ = fixture(Path(directory))
                args.output.mkdir()
                pixels = args.corpus / scene['path']
                def encode(command, folder):
                    if change == 'encode':
                        pixels.write_bytes(b'!' * scene['bytes'])
                    (folder / 'encoded.mkv').write_bytes(b'encoded')
                    return dict(returncode=0)
                def inspect(encoded, *_):
                    if change == 'inspect':
                        encoded.write_bytes(b'changed')
                    return {}
                def elementary(encoded, *_):
                    if change == 'elementary':
                        encoded.write_bytes(b'damaged')
                    return []
                if change == 'before':
                    pixels.write_bytes(b'!' * scene['bytes'])
                with patch.object(HOST, 'encode', side_effect=encode), patch.object(HOST, 'inspect', side_effect=inspect), patch.object(codec_fixtures, 'elementary', side_effect=elementary), self.assertRaises(ValueError):
                    profiles.trial(args, meta, scene, 'high', 'cabac')
                self.assertFalse(any(args.output.rglob('result.json')))

    def test_t2348_rejects_empty_nal_and_missing_parameter_kind(self):
        prefix = bytes.fromhex('000001')
        sps, pps = prefix + b'gsps', prefix + b'hpps'
        for malformed in [sps + sps, pps + pps, sps + pps + prefix, sps + prefix + pps]:
            with self.subTest(packet=malformed), self.assertRaises(ValueError):
                codec_fixtures.config_for(malformed, 'h264')
        self.assertEqual(codec_fixtures.config_for(pps + sps, 'h264'), sps + pps)

    def test_t2359_rejects_noncanonical_package_before_device_access(self):
        import decoder_plan
        from types import SimpleNamespace
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            args = SimpleNamespace(plan=root/'plan', provenance=root/'provenance', output=root/'output', serial='device')
            args.plan.write_text(json.dumps([dict(scene='motion', profile='legacy', rate=60,
                                                 trial=0, seconds=10, warmup=2)]))
            args.provenance.write_text(json.dumps(dict(package='candidate', apk_sha256='0'*64)))
            with patch.object(decoder_plan, 'Device', side_effect=AssertionError('unexpected device access')), self.assertRaises(ValueError):
                decoder_plan.run(args, lambda _: nullcontext())

    def test_t2330_plan_digest_identifies_bytes_that_were_parsed(self):
        import decoder_plan
        from types import SimpleNamespace
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            args = SimpleNamespace(plan=root/'plan', provenance=root/'provenance', output=root/'output', serial='device')
            args.provenance.write_text(json.dumps(dict(package='com.blent.decoderbench.candidate', apk_sha256='0'*64)))
            plan = json.dumps([dict(scene='motion', profile='legacy', rate=60,
                                    seconds=2, warmup=0, trial=0, fixture='clip')]).encode()
            args.plan.write_bytes(plan)
            parse = json.loads
            def swap(data):
                result = parse(data)
                if isinstance(result, list):
                    args.plan.write_bytes(b'[]')
                return result
            with patch.object(json, 'loads', side_effect=swap), patch.object(decoder_plan, 'Device') as device, patch.object(decoder_plan.DEVICE, 'trial'):
                device.return_value.fingerprint.return_value = 'fixture'
                device.return_value.apk_sha256.return_value = '0'*64
                decoder_plan.run(args, lambda _: nullcontext())
            saved = parse((args.output/'metadata.json').read_text())
            self.assertEqual(saved['plan_sha256'], hashlib.sha256(plan).hexdigest())

    def test_t2331_cli_rejects_empty_plan_before_install(self):
        import probe_install
        cli = load('decoder-plan')
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root/'plan').write_text('[]')
            (root/'prov').write_text('{"package":"com.blent.decoderbench.candidate"}')
            argv = ['bench', '--serial', 'fixture', '--plan', str(root/'plan'), '--provenance', str(root/'prov'),
                    '--output', str(root/'out'), '--apk', str(root/'apk')]
            with patch.object(sys, 'argv', argv), patch.object(probe_install, 'probe', side_effect=AssertionError('unexpected install')), self.assertRaises(ValueError):
                cli.main()

    def test_t2331_invalid_or_empty_plans_never_create_measurement_output(self):
        import decoder_plan
        with self.assertRaises(ValueError):
            decoder_plan.validate([])
        cli = load('codec-latency')
        good = dict(encoder='libx264', scene='text', selected_quantizer=8)
        bad = dict(good, selected_quantizer=None)
        cases = [('0', [good]), ('-1', [good]), ('1', []), ('1', [good, bad])]
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root/'metadata.json').write_text(json.dumps(dict(scenes=[dict(scene='text')])))
            for count, selections in cases:
                (root/'selection').write_text(json.dumps(dict(completed=True, selections=selections)))
                argv = ['bench', '--trials', count, '--corpus', str(root), '--output', str(root/'output'),
                        '--selection', str(root/'selection')]
                with patch.object(sys, 'argv', argv), self.subTest(count=count), self.assertRaises(ValueError):
                    cli.main()
                self.assertFalse((root/'output').exists())

    def test_t2409_fixture_export_preflights_every_requested_match(self):
        cli = load('codec-fixtures')
        good = dict(encoder='libx264', scene='text', selected_quantizer=8, selection={'result': {}})
        exhausted = dict(good, encoder='libx265', selected_quantizer=None, selection=None)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root/'metadata.json').write_text('{}')
            cases = [([], 'No eligible quality matches in codec selection'),
                     ([exhausted], 'No eligible quality match for text / libx265'),
                     ([good, exhausted], 'No eligible quality match for text / libx265')]
            for selections, diagnostic in cases:
                output = root / f'output-{len(selections)}'
                args = ['fixtures', '--corpus', str(root), '--selection', str(root/'selection.json'),
                        '--output', str(output)]
                document = dict(completed=True, selections=selections)
                (root/'selection.json').write_text(json.dumps(document))
                with self.subTest(count=len(selections)), patch.object(sys, 'argv', args), \
                        patch.object(ARTIFACTS, 'selection', wraps=ARTIFACTS.selection) as verify:
                    with self.assertRaisesRegex(ValueError, diagnostic):
                        cli.main()
                    self.assertFalse(output.exists())
                    verify.assert_not_called()

    def test_t2409_search_reports_exhaustion_without_claiming_a_selection(self):
        good = dict(encoder='libx264', scene='text', selected_quantizer=8, selection={'result': {}})
        exhausted = dict(good, encoder='libx265', selected_quantizer=None, selection=None)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root/'metadata.json').write_text(json.dumps(dict(scenes=[dict(scene='text')])))
            output = root/'output'
            args = ['match', '--corpus', str(root), '--sweep', str(root), '--output', str(output)]
            stdout = io.StringIO()
            with patch.object(sys, 'argv', args), patch.object(HOST, 'ENCODERS', ('libx264', 'libx265')), \
                    patch.object(MATCH, 'measure', return_value=({}, 'reference')), \
                    patch.object(MATCH, 'select', side_effect=[good, exhausted]), redirect_stdout(stdout):
                MATCH.main()
            report = json.loads((output/'selection.json').read_text())
            self.assertTrue(report['completed'])
            self.assertEqual(report['selections'], [good, exhausted])
            self.assertIn('SELECTED text libx264 8', stdout.getvalue())
            self.assertIn('NO QUALITY MATCH text libx265', stdout.getvalue())
            self.assertNotIn('SELECTED text libx265', stdout.getvalue())

    def test_t2350_oversized_completed_line_and_surplus_records_rejected(self):
        import codec_latency
        from unittest.mock import Mock
        stream = Mock()
        scenarios = [(b'#' * 65536, b'x\n'), (b'#h\n' * 65,), (b'0,0,0,1,1,ck\n' * 2,)]
        for chunks in scenarios:
            with self.subTest(lengths=list(map(len, chunks))):
                output = codec_latency.PacketOutput(1)
                with patch.object(codec_latency.os, 'read', side_effect=chunks), self.assertRaises(ValueError):
                    for _ in chunks:
                        output.read(stream)

    def test_t2360_replay_hashes_reference_once_before_and_once_after(self):
        import codec_latency
        with tempfile.TemporaryDirectory() as directory:
            args, meta, scene, _, selected = fixture(Path(directory))
            args.output.mkdir()
            result = dict(frames=[dict(admitted_ns=1)], packets=[dict(pts=0, observed_ns=2)])
            with patch.object(ARTIFACTS, 'raw', wraps=ARTIFACTS.raw) as raw, patch.object(codec_latency, 'replay', return_value=result):
                codec_latency.trial(args, meta, selected, 0)
                self.assertEqual(raw.call_count, 2)

    def test_t2366_interrupted_sweep_never_publishes_completed_selection(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root/'metadata.json').write_text(json.dumps(dict(scenes=[dict(scene='text')])))
            out = root/'out'
            result = dict(selected_quantizer=8)
            argv = ['match', '--corpus', str(root), '--output', str(out), '--sweep', str(root)]
            with patch.object(sys, 'argv', argv), patch.object(MATCH, 'measure', return_value=({}, 'path')), patch.object(MATCH, 'select', side_effect=[result, ValueError('interrupted')]), self.assertRaises(ValueError):
                MATCH.main()
            self.assertFalse((out/'selection.json').exists())
            progress = json.loads((out/'selection.progress.json').read_text())
            self.assertFalse(progress['completed'])
            with self.assertRaises(ValueError):
                ARTIFACTS.completed_selections(progress)

    def test_t2351_progress_classification_survives_slow_encode(self):
        import codec_progress
        state = codec_progress.FrameProgress(0)
        self.assertEqual(state.observe(b'frame=1', 170), 1)
        self.assertFalse(state.stalled(200))
        self.assertIsNone(state.observe(b'frame=1', 300))
        self.assertTrue(state.stalled(351))
        self.assertEqual(state.observe(b'frame=2', 352), 2)
        self.assertFalse(state.stalled(400))

    def test_t2367_mismatched_completed_result_never_claims_trial(self):
        import decoder_device
        from types import SimpleNamespace
        from unittest.mock import MagicMock
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            args = SimpleNamespace(output=root, serial='stub', warmup=0, seconds=2)
            fixture = root / 'clip'
            fixture.write_bytes(b'clip')
            device = MagicMock()
            device.battery.return_value = device.thermal.return_value = ''
            device.capture.return_value = ''
            device.upload.return_value = hashlib.sha256(b'clip').hexdigest()
            wrong = dict(completed=True, run_id='previous', fixture_sha256='wrong', profile='legacy',
                         send_fps=60, stats=dict(rendered=1), sent=1)
            device.wait_json.return_value = wrong
            with patch.object(decoder_device, 'Device', return_value=device), self.assertRaises(ValueError):
                decoder_device.trial(args, 'candidate', 'legacy', 'motion', 60, 0, fixture=fixture)
            self.assertFalse(any(root.rglob('result.json')))
