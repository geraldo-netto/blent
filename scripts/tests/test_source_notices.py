"""T2771 source inventory and prefix publication."""
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
import sys

REPO = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO / 'packaging/appimage'))


class SourceNotices(unittest.TestCase):
    def test_t2771_source_manifest_tracks_staged_files_and_replaces_inventory(self):
        import source_notices as notices
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            stage = root / 'custom prefix/bin'
            stage.mkdir(parents=True)
            program = stage / 'blent-gui'
            program.write_text('first')
            crate = root / 'crate'
            crate.mkdir()
            (crate / 'LICENSE').write_text('fixture license <script>')
            package = dict(name='fixture', version='1', source='registry+fixture',
                           license='MIT', license_file=None, manifest_path=str(crate / 'Cargo.toml'))
            selection = dict(package=package, build_manifests=['gui/Cargo.toml'])
            with patch.object(notices, 'release_packages', side_effect=[[selection], []]) as graph:
                bundle = root / 'bundle'
                notices.collect(REPO, stage, bundle)
                graph.assert_called_once_with(REPO, notices.run, audio=False)
                manifest = bundle / 'manifest.json'
                first = json.loads(manifest.read_text())
                self.assertEqual(first['rust'][0]['name'], 'fixture')
                self.assertEqual((bundle / 'fixture-1/LICENSE').read_text(), 'fixture license <script>')
                page = (bundle / 'index.html').read_text()
                self.assertIn('fixture license &lt;script&gt;', page)
                self.assertIn('manifest.json', page)
                (stage / 'blent-audio').touch()
                program.write_text('second')
                bundle = root / 'replacement'
                notices.collect(REPO, stage, bundle)
                graph.assert_called_with(REPO, notices.run, audio=True)
                second = json.loads((bundle / 'manifest.json').read_text())
                self.assertNotEqual(first['files'], second['files'])
                self.assertFalse((bundle / 'fixture-1').exists())
                self.assertEqual(second['rust'], [])
                self.assertIn('system', second['dependencies'])
