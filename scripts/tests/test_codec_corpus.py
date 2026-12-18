"""T518: corpus generation owns and closes the source it hashes."""
from pathlib import Path
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

from PIL import Image

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'benchmarks'))
import codec_corpus as CORPUS


class CorpusOwnershipTests(unittest.TestCase):
    def test_t2643_static_text_serializes_once_and_keeps_each_frame(self):
        frames = 5
        frame_bytes = 64 * 64 * 3 // 2
        source = Image.new('RGB', (64, 64), 'white')
        with source, tempfile.TemporaryDirectory() as directory:
            args = SimpleNamespace(output=Path(directory), frames=frames)
            with patch.object(Image.Image, 'tobytes', autospec=True, side_effect=Image.Image.tobytes) as serialized, \
                    patch.object(CORPUS, 'WIDTH', 64), patch.object(CORPUS, 'HEIGHT', 64):
                row = CORPUS.corpus('text', args, source)
            encoded = (Path(directory) / row['path']).read_bytes()
            self.assertEqual(len(encoded), frames * frame_bytes)
            self.assertEqual(encoded, encoded[:frame_bytes] * frames)
            self.assertEqual(serialized.call_count, 1)

    def test_t518_corpus_closes_hash_reader_before_returning(self):
        with tempfile.TemporaryDirectory() as directory:
            args = SimpleNamespace(output=Path(directory), frames=1)
            opened = []
            real_open = Path.open
            def capture(path, *args, **kwargs):
                stream = real_open(path, *args, **kwargs)
                if path.suffix == '.nv12' and args == ('rb',):
                    opened.append(stream)
                return stream
            try:
                with patch.object(Path, 'open', capture), patch.object(CORPUS, 'WIDTH', 64), \
                        patch.object(CORPUS, 'HEIGHT', 64):
                    row = CORPUS.corpus('text', args, Image.new('RGB', (64, 64), 'white'))
                self.assertEqual(row['bytes'], 64*64*3//2)
                self.assertEqual(len(opened), 1)
                self.assertTrue(opened[0].closed, 'corpus returned with its hash reader still open')
            finally:
                for stream in opened:
                    stream.close()


if __name__ == '__main__':
    unittest.main()
