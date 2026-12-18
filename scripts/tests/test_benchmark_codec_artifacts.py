"""T469: benchmark provenance follows the bytes, not copied hash strings."""
import ctypes
import hashlib
import importlib.util
import io
import json
from pathlib import Path
import struct
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1] / 'benchmarks'
sys.path.insert(0, str(ROOT))


def load(name):
    spec = importlib.util.spec_from_file_location(name.replace('-', '_'), ROOT / (name + '.py'))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


import codec_artifacts as ARTIFACTS
import codec_host as HOST
import codec_latency as LATENCY

MATCH, FIXTURES = map(load, ['codec-match', 'codec-fixtures'])


def fixture(root):
    corpus = root / 'corpus'
    corpus.mkdir()
    pixels = bytes(range(24))
    (corpus / 'static.nv12').write_bytes(pixels)
    scene = dict(scene='static', path='static.nv12', bytes=len(pixels), sha256=hashlib.sha256(pixels).hexdigest())
    meta = dict(width=4, height=4, frames=1, fps=60, pixel_format='nv12', scenes=[scene])
    (corpus / 'metadata.json').write_text(json.dumps(meta))
    folder = root / 'sweep/static-libx264-q18'
    folder.mkdir(parents=True)
    encoded = b'fixture encoded payload'
    (folder / 'encoded.mkv').write_bytes(encoded)
    (folder / 'decode.log').write_text('')
    row = dict(returncode=0, scene='static', encoder='libx264', quality=18,
               reference_sha256=scene['sha256'], decoded_frames=1,
               reference_format={key: meta[key] for key in ['width', 'height', 'frames', 'fps', 'pixel_format']},
               encoded_bytes=len(encoded), sha256=hashlib.sha256(encoded).hexdigest(),
               stream=dict(codec_name='h264', width=4, height=4), psnr_db={'all': 40})
    result = folder / 'result.json'
    result.write_text(json.dumps(row))
    selected = dict(scene='static', encoder='libx264', selected_quantizer=18,
                    selection=dict(path=str(result), result=row))
    args = SimpleNamespace(corpus=corpus, sweep=root / 'sweep', output=root / 'output',
                           vaapi_device='/not-used', async_depth=None)
    return args, meta, scene, row, selected


class RectCodecValidationTests(unittest.TestCase):
    def test_t2405_failed_native_encoding_never_returns_evidence(self):
        rect = load('rect-fixtures')
        codecs = rect.RectCodecs()
        for codec, library, symbol, size in [
            (1, codecs.lz4, 'LZ4_compress_default', 0),
            (2, codecs.zstd, 'ZSTD_compress', -1),
        ]:
            with self.subTest(codec=codec), patch.object(library, symbol, return_value=size):
                with self.assertRaisesRegex(ValueError, 'compress'):
                    codecs.encode(codec, b'good')

    def test_t2404_encoding_does_not_read_unused_native_capacity(self):
        codecs = load('rect-fixtures').RectCodecs()
        raw = bytes(8192)
        for codec, capacity in [(1, codecs.lz4.LZ4_compressBound(len(raw))),
                                (2, codecs.zstd.ZSTD_compressBound(len(raw)))]:
            with self.subTest(codec=codec):
                self.assert_exact_native_prefix(codecs, codec, raw, capacity)

    def assert_exact_native_prefix(self, codecs, codec, raw, capacity):
        class CompressionScratch(ctypes.Array):
            _type_ = ctypes.c_char
            _length_ = capacity

        def reject_whole_buffer(_scratch):
            raise AssertionError('must not copy unused native compression capacity')

        CompressionScratch.raw = property(reject_whole_buffer)
        expected = codecs.encode(codec, raw)
        output = CompressionScratch()
        decoded = ctypes.create_string_buffer(len(raw))
        self.assertLess(len(expected), capacity)
        with patch.object(ctypes, 'create_string_buffer', side_effect=[output, decoded]):
            encoded = codecs.encode(codec, raw)
        self.assertEqual(encoded, expected)
        self.assertEqual(codecs.decode(codec, encoded, len(raw)), raw)

    def test_t2405_wrong_native_decoded_length_is_rejected(self):
        rect = load('rect-fixtures')
        codecs = rect.RectCodecs()
        for codec in [1, 2]:
            with self.subTest(codec=codec):
                packed = codecs.encode(codec, b'good')
                with self.assertRaisesRegex(ValueError, 'decoded length'):
                    codecs.decode(codec, packed, 5)

    def test_t2405_codec_reconstruction_must_match_source(self):
        rect = load('rect-fixtures')
        codecs = rect.RectCodecs()
        with patch.object(codecs, 'decode', return_value=b'baad'):
            with self.assertRaisesRegex(ValueError, 'reconstruct'):
                codecs.encode(1, b'good')

    def test_t2405_reconstruction_failure_writes_no_record(self):
        rect = load('rect-fixtures')
        codecs = rect.RectCodecs()
        previous = rect.np.zeros((1, 1, 3), dtype=rect.np.uint8)
        frame = rect.np.ones_like(previous)
        with io.BytesIO() as left, io.BytesIO() as right:
            with self.assertRaisesRegex(ValueError, 'reconstruct'):
                rect.write_update([left, right], codecs, lambda *_: 42, (0, 0, 0, 0), b'', frame, previous, frame.tobytes())
            self.assertEqual((left.getvalue(), right.getvalue()), (b'', b''))


class ArtifactTests(unittest.TestCase):
    def test_t2266_rect_fixture_reports_the_complete_encoded_stream(self):
        rect = load('rect-fixtures')
        frame = bytes.fromhex('000001670100000168020000016503')
        stream = frame + b'extra bytes outside the sampled packet'
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory)
            (output / 'motion-60.h264').write_bytes(stream)
            row = dict(scene='motion', rate=60, count=1)
            with patch.object(rect.subprocess, 'run'), patch.object(rect.artifacts, 'extract_packets', return_value=[frame]):
                rect.h264(SimpleNamespace(output=output), row, dict(options=[]))
            self.assertEqual(row['h264_bytes'], len(stream))
            self.assertEqual(row['h264_sha256'], hashlib.sha256(stream).hexdigest())
            self.assertTrue((output / 'motion-60.video').is_file())

    def test_t2706_rect_h264_rejects_wrong_count_before_config_or_fixture(self):
        rect = load('rect-fixtures')
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory)
            row = dict(scene='motion', rate=60, count=2)
            for frames in ([], [b'not decoder configuration']):
                with self.subTest(count=len(frames)), patch.object(rect.subprocess, 'run'), patch.object(rect.artifacts, 'extract_packets', return_value=frames):
                    with self.assertRaisesRegex(ValueError, 'encoded packet count'):
                        rect.h264(SimpleNamespace(output=output), row, dict(options=[]))
                    self.assertFalse((output / 'motion-60.video').exists())
                    self.assertNotIn('h264_sha256', row)

    def test_t2707_idle_control_rejects_non_idr_before_recording_evidence(self):
        rect = load('rect-fixtures')
        idr = b'\0\0\0\1\x65x'
        inter = b'\0\0\1\x41x'
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory)
            (output / 'text-5.video').write_bytes(b'source replay')
            frames = [idr, inter, inter, inter, inter, inter]
            with self.assertRaisesRegex(ValueError, 'IDR at source frame 5'):
                rect.idle_control(output, b'configuration', frames)
            self.assertFalse((output / 'text-1.video').exists())
            self.assertFalse((output / 'idle-control.json').exists())
            frames[5] = idr
            rect.idle_control(output, b'configuration', frames)
            evidence = json.loads((output / 'idle-control.json').read_text())
            self.assertEqual(evidence['selected_picture_indices'], [0, 5])
            self.assertTrue(evidence['all_selected_pictures_are_idr'])

    def test_t2267_packet_probe_selects_optional_flags(self):
        result = json.dumps(dict(packets=[dict(pos='0', size='2', flags='K_')]))
        with patch.object(ARTIFACTS.subprocess, 'check_output', return_value=result) as probe:
            self.assertEqual(ARTIFACTS.probe_packets('sample.h264', True),
                             [dict(pos='0', size='2', flags='K_')])
        self.assertIn('packet=pos,size,flags', probe.call_args.args[0])
        with patch.object(ARTIFACTS.subprocess, 'check_output', return_value='{"packets":[]}') as probe:
            self.assertEqual(ARTIFACTS.probe_packets('sample.h264'), [])
        self.assertIn('packet=pos,size', probe.call_args.args[0])

    def test_t2267_packet_extraction_preserves_flags_and_checks_ranges(self):
        rows = [dict(pos='1', size='2', flags='K_'), dict(pos='4', size='1', flags='__')]
        with patch.object(ARTIFACTS, 'probe_packets', return_value=rows) as probe, \
             tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'stream.h264'
            path.write_bytes(b'abcdef')
            self.assertEqual(ARTIFACTS.extract_packets(path, True, True), [b'bc', b'e'])
            probe.assert_called_once_with(path, True)
        for invalid in [dict(pos='-1', size='1'), dict(pos='0', size='0'), dict(pos='5', size='2')]:
            with self.subTest(row=invalid), self.assertRaises(ValueError):
                ARTIFACTS.packet_payloads(b'abcde', [invalid])
        with patch.object(ARTIFACTS, 'probe_packets', return_value=[dict(pos='0', size='1', flags='_')]), \
             tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'stream.h264'
            path.write_bytes(b'x')
            with self.assertRaisesRegex(ValueError, 'random-access'):
                ARTIFACTS.extract_packets(path, True, True)

    def test_t2267_camera_and_usdb_writers_keep_distinct_framing_and_bounds(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            camera = root / 'camera.bin'
            ARTIFACTS.write_camera(camera, [b'frame', b'next'])
            self.assertEqual(camera.read_bytes(), b'\x00\x00\x00\x02\x00\x00\x00\x05frame\x00\x00\x00\x04next')
            usdb = root / 'video.bin'
            FIXTURES.write_fixture(usdb, 'video/avc', dict(width=1280, height=800, fps=60, frames=1), b'config', [b'frame'])
            self.assertEqual(usdb.read_bytes(), b'USDB0002' + struct.pack('>4IH', 1280, 800, 60, 1, 9) + b'video/avc' +
                             b'\x00\x00\x00\x06config\x00\x00\x00\x05frame')
            with self.assertRaises(ValueError):
                ARTIFACTS.write_camera(root / 'oversized-camera.bin', [b'x' * (2 * 1024 * 1024 + 1)])
            with self.assertRaises(ValueError):
                FIXTURES.write_fixture(root / 'oversized-usdb.bin', 'video/avc',
                                       dict(width=16, height=16, fps=1, frames=1), b'config',
                                       [b'x' * (8 * 1024 * 1024 + 1)])

    def test_t2306_failed_writes_preserve_fixtures_and_allow_retry(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            camera, video = root / 'camera', root / 'video'
            camera.write_bytes(b'previous camera')
            with self.assertRaises(ValueError):
                ARTIFACTS.write_camera(camera, [b'good', b''])
            self.assertEqual(camera.read_bytes(), b'previous camera')
            with self.assertRaises(ValueError):
                FIXTURES.write_fixture(video, 'video/avc', dict(width=16, height=16, fps=30, frames=2), b'cfg', [b'good', b''])
            self.assertEqual(list(root.iterdir()), [camera])
            FIXTURES.write_fixture(video, 'video/avc', dict(width=16, height=16, fps=30, frames=1), b'cfg', [b'good'])
            original = video.read_bytes()
            with self.assertRaises(FileExistsError):
                FIXTURES.write_fixture(video, 'video/avc', dict(width=16, height=16, fps=30, frames=1), b'cfg', [b'other'])
            self.assertEqual(video.read_bytes(), original)
            self.assertEqual(set(root.iterdir()), {camera, video})

    def test_t469_same_length_raw_change_is_rejected_before_encoding_or_replay(self):
        for module in [HOST, LATENCY]:
            with self.subTest(module=module.__name__), tempfile.TemporaryDirectory() as directory:
                args, meta, scene, _, selected = fixture(Path(directory))
                (args.corpus / scene['path']).write_bytes(b'x' * scene['bytes'])
                args.output.mkdir()
                with patch.object(HOST, 'encode', return_value=dict(returncode=1, wall_seconds=1)) as encode, \
                     patch.object(LATENCY, 'replay', return_value=dict(frames=[dict(admitted_ns=0)], packets=[dict(pts=0, observed_ns=1)])) as replay:
                    with self.assertRaises(ValueError):
                        if module is HOST:
                            HOST.trial(args, meta, scene, 'libx264', 18)
                        else:
                            LATENCY.trial(args, meta, selected, 0)
                    encode.assert_not_called(); replay.assert_not_called()

    def test_t469_cache_rejects_substituted_encoded_bytes_and_stale_dimensions(self):
        for mutation in ['encoded', 'raw', 'dimensions', 'size', 'identity', 'fps']:
            with self.subTest(mutation=mutation), tempfile.TemporaryDirectory() as directory:
                args, meta, scene, row, selected = fixture(Path(directory))
                result = Path(selected['selection']['path'])
                if mutation == 'encoded':
                    result.with_name('encoded.mkv').write_bytes(b'x' * row['encoded_bytes'])
                elif mutation == 'raw':
                    (args.corpus / scene['path']).write_bytes(b'x' * scene['bytes'])
                elif mutation == 'dimensions':
                    meta['width'], meta['height'] = 2, 8
                elif mutation == 'size':
                    scene['bytes'] += 1
                elif mutation == 'fps':
                    meta['fps'] = 30
                else:
                    row['encoder'] = 'libx265'
                    result.write_text(json.dumps(row))
                with self.assertRaises(ValueError):
                    MATCH.measure(args, meta, scene, 'libx264', 18)

    def test_t469_matching_artifacts_keep_quality_and_skip_encoding(self):
        with tempfile.TemporaryDirectory() as directory:
            args, meta, scene, expected, _ = fixture(Path(directory))
            with patch.object(MATCH.HOST, 'trial') as encode:
                row, _ = MATCH.measure(args, meta, scene, 'libx264', 18)
            self.assertEqual(row, expected)
            encode.assert_not_called()

    def test_t469_fixture_export_rejects_replaced_encoded_source(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            args, _, _, row, selected = fixture(root)
            Path(selected['selection']['path']).with_name('encoded.mkv').write_bytes(b'x' * row['encoded_bytes'])
            selection = root / 'selection.json'
            selection.write_text(json.dumps(dict(completed=True, selections=[selected])))
            argv = ['codec-fixtures', '--corpus', str(args.corpus), '--output', str(args.output), '--selection', str(selection)]
            with patch.object(sys, 'argv', argv), patch.object(FIXTURES, 'elementary') as export, \
                 patch.object(FIXTURES, 'annex_frames', return_value=[b'frame']), \
                 patch.object(FIXTURES, 'config_for', return_value=b'config'):
                with self.assertRaises(ValueError):
                    FIXTURES.main()
                export.assert_not_called()

    def test_t2298_historical_command_cannot_replace_current_provenance(self):
        with tempfile.TemporaryDirectory() as directory:
            args, meta, scene, row, selected = fixture(Path(directory))
            del row['reference_format']
            row['command'] = ['ffmpeg', '-video_size', '4x4', '-framerate', '60', '-frames:v', '1', '-pixel_format', 'nv12']
            path = Path(selected['selection']['path'])
            path.write_text(json.dumps(row))
            before = path.read_bytes()
            with self.assertRaisesRegex(ValueError, 'fresh measurement'):
                MATCH.measure(args, meta, scene, 'libx264', 18)
            self.assertEqual(path.read_bytes(), before)

    def test_t469_changed_selection_metadata_is_rejected_before_replay(self):
        with tempfile.TemporaryDirectory() as directory:
            args, meta, scene, _, selected = fixture(Path(directory))
            selected['selection']['result']['quality'] = 19
            args.output.mkdir()
            with patch.object(LATENCY, 'replay') as replay:
                with self.assertRaises(ValueError):
                    LATENCY.trial(args, meta, selected, 0)
                replay.assert_not_called()


if __name__ == '__main__':
    unittest.main()
