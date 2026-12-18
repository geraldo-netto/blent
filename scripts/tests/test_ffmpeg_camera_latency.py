"""T2651: private picture mapping and exact subprocess lifetime."""
import asyncio
from pathlib import Path
import signal
import sys
import tempfile
import unittest
from unittest.mock import patch

if sys.platform != 'linux':
    raise unittest.SkipTest('Linux camera pipe benchmark fixture')

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'benchmarks'))
import ffmpeg_camera_latency as latency

AUD = b'\0\0\0\1\x09'
MAX_CLIP_BYTES = 64 * 1024 * 1024


class CameraLatencyInputTests(unittest.IsolatedAsyncioTestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.path = Path(directory.name) / 'clip.h264'

    def test_t2651_mapping_enforces_cap_and_preserves_picture_extents(self):
        for contents in (b'', b'prefix' + AUD):
            self.path.write_bytes(contents)
            with self.subTest(contents=contents), self.assertRaisesRegex(ValueError, 'initial AUD'):
                with latency.access_units(self.path):
                    self.fail('accepted invalid input')
        with self.path.open('wb') as stream:
            stream.write(AUD)
            stream.seek(MAX_CLIP_BYTES - len(AUD) - 1)
            stream.write(AUD + b'z')
        with latency.access_units(self.path) as (data, offsets):
            self.assertEqual(offsets, [0, MAX_CLIP_BYTES - len(AUD) - 1, MAX_CLIP_BYTES])
            self.assertEqual(data[offsets[-2]:offsets[-1]], AUD + b'z')
            with memoryview(data) as view:
                self.assertTrue(view.readonly)
        self.assertTrue(data.closed)
        with self.path.open('r+b') as stream:
            stream.truncate(MAX_CLIP_BYTES + 1)
        with self.assertRaisesRegex(ValueError, 'exceeds 64 MiB'):
            with latency.access_units(self.path):
                self.fail('accepted oversized input')

    async def test_t2651_original_child_cancellation_releases_mapped_stdin(self):
        self.path.write_bytes(AUD + bytes(524288))
        child_started = asyncio.Event()
        original = None

        async def hold_picture(child, packet, _frame_bytes):
            nonlocal original
            original = child
            child.stdin.write(packet)
            child_started.set()
            await child.stdin.drain()
            self.fail('blocked child drained all input')

        command = [sys.executable, '-c', 'import threading; threading.Event().wait()']
        with latency.access_units(self.path) as (data, offsets), tempfile.TemporaryFile() as errors:
            with patch.object(latency, 'picture', side_effect=hold_picture):
                task = asyncio.create_task(latency.run(command, data, offsets, 1, errors))
                try:
                    await asyncio.wait_for(child_started.wait(), 3)
                    self.assertGreater(original.stdin.transport.get_write_buffer_size(), 65536)
                    task.cancel()
                    with self.assertRaises(asyncio.CancelledError):
                        await task
                finally:
                    if not task.done():
                        task.cancel()
                        await asyncio.gather(task, return_exceptions=True)
            self.assertEqual(original.returncode, -signal.SIGKILL)
        self.assertTrue(data.closed)

    async def test_t2651_decoder_eof_preserves_failure_and_releases_mapping(self):
        self.path.write_bytes(AUD + b'clip')
        command = [sys.executable, '-c', 'import sys; sys.stdin.buffer.read(1); raise SystemExit(17)']
        with latency.access_units(self.path) as (data, offsets), tempfile.TemporaryFile() as errors:
            with self.assertRaises(asyncio.IncompleteReadError):
                await latency.run(command, data, offsets, 1, errors)
        self.assertTrue(data.closed)
