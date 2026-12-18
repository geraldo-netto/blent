"""T1913: packages ship user documentation, never local historical evidence."""
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

REPO = Path(__file__).resolve().parents[2]


class DistributionDocsTest(unittest.TestCase):
    def test_t1913_copier_excludes_local_evidence_trees(self):
        with tempfile.TemporaryDirectory() as directory:
            root, dest = Path(directory) / 'source', Path(directory) / 'staged'
            files = {'README.md': 'readme', 'docs/installation.md': 'install', 'docs/benchmarks.md': 'summary',
                     'docs/assets/logo.svg': '<svg/>', 'docs/reviews/2026-12-03-review.md': 'evidence',
                     'docs/reviews/artifacts/run/summary.json': '{}', 'docs/benchmarks/run/samples.jsonl': '{}'}
            for name, text in files.items():
                (root / name).parent.mkdir(parents=True, exist_ok=True)
                (root / name).write_text(text)
            (root / 'packaging').mkdir()
            (root / 'packaging/distribution-docs.txt').write_text('README.md\ndocs/assets/logo.svg\ndocs/benchmarks.md\ndocs/installation.md\n')
            (root / 'scripts').mkdir()
            shutil.copy2(REPO / 'scripts/copy-distribution-docs.sh', root / 'scripts')
            subprocess.run(['bash', root / 'scripts/copy-distribution-docs.sh', dest], check=True)
            staged = sorted(p.relative_to(dest).as_posix() for p in dest.rglob('*') if p.is_file())
            self.assertEqual(staged, ['README.md', 'docs/assets/logo.svg', 'docs/benchmarks.md',
                                      'docs/installation.md'], 'T1913: evidence trees were staged')
            self.assertEqual((dest / 'docs/installation.md').read_text(), 'install')

    def test_t2395_inventory_covers_every_maintained_document_and_notice(self):
        manifest = (REPO / 'packaging/distribution-docs.txt').read_text().splitlines()
        selected = subprocess.check_output(['git', 'ls-files', '-z', '--', 'docs/', 'licenses/'], cwd=REPO)
        tracked = selected.decode().strip('\0').split('\0')
        self.assertCountEqual([path for path in manifest if path.startswith(('docs/', 'licenses/'))], tracked)

    def test_t2061_evidence_check_rejects_force_added_paths(self):
        check = REPO / 'scripts/ci/check-evidence.sh'
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            subprocess.run(['git', 'init', '-q'], cwd=root, check=True)
            shutil.copyfile(REPO / '.gitignore', root / '.gitignore')
            for name in ['docs/benchmarks.md', 'scripts/benchmarks/tool.py',
                         'docs/reviews/run.md', 'docs/benchmarks/run/results.json']:
                path = root / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.touch()
            subprocess.run(['git', 'add', '.'], cwd=root, check=True)
            subprocess.run(['bash', check], cwd=root, check=True)
            for name in ['docs/reviews/run.md', 'docs/benchmarks/run/results.json']:
                subprocess.run(['git', 'add', '-f', name], cwd=root, check=True)
                result = subprocess.run(['bash', check], cwd=root, capture_output=True, text=True)
                self.assertEqual(result.returncode, 1)
                self.assertIn(name, result.stderr)
                subprocess.run(['git', 'rm', '--cached', '-q', name], cwd=root, check=True)

    def test_t2395_empty_directory_and_escaped_inventory_entries_fail(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory) / 'source'
            (root / 'packaging').mkdir(parents=True)
            (root / 'scripts').mkdir()
            (root / 'docs').mkdir()
            outside = root.parent / 'local.md'
            outside.write_text('local working copy')
            shutil.copy2(REPO / 'scripts/copy-distribution-docs.sh', root / 'scripts')
            for manifest in ('', 'docs\n', '../local.md\n', f'{outside}\n'):
                with self.subTest(manifest=manifest):
                    (root / 'packaging/distribution-docs.txt').write_text(manifest)
                    result = subprocess.run(['bash', root / 'scripts/copy-distribution-docs.sh', root / 'out'],
                                            capture_output=True)
                    self.assertNotEqual(result.returncode, 0)
                    self.assertFalse((root / 'out').exists())

    def test_t2395_declared_regular_file_rejects_an_aliased_directory(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / 'packaging').mkdir()
            (root / 'scripts').mkdir()
            (root / 'assets').mkdir()
            (root / 'assets/readme.md').write_text('fixture documentation')
            (root / 'docs').symlink_to('assets', target_is_directory=True)
            (root / 'packaging/distribution-docs.txt').write_text('docs/readme.md\n')
            shutil.copy2(REPO / 'scripts/copy-distribution-docs.sh', root / 'scripts')
            result = subprocess.run(['bash', root / 'scripts/copy-distribution-docs.sh', root / 'out'],
                                    capture_output=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertFalse((root / 'out').exists())

    def test_t1913_missing_selected_path_fails(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / 'packaging').mkdir()
            (root / 'packaging/distribution-docs.txt').write_text('MISSING.md\n')
            (root / 'scripts').mkdir()
            shutil.copy2(REPO / 'scripts/copy-distribution-docs.sh', root / 'scripts')
            result = subprocess.run(['bash', root / 'scripts/copy-distribution-docs.sh', root / 'out'],
                                    capture_output=True)
            self.assertNotEqual(result.returncode, 0)


if __name__ == '__main__':
    unittest.main()
