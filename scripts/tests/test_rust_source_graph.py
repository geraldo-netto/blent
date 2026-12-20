"""T1281: select the actual release roots/features and normal/build closure."""
import json
import itertools
import hashlib
import tarfile
from pathlib import Path
import subprocess
import sys
import tempfile
import shutil
import unittest
from unittest.mock import patch

REPO = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO / 'packaging/appimage'))
import sources
import rust_build
import rust_graph


def package(name, source='registry'):
    return dict(id=name, name=name, version='1.0.0', source=source,
                manifest_path=str(REPO / name / 'Cargo.toml'))


class RustGraphTest(unittest.TestCase):
    def setUp(self):
        self.packages = [package('blent', None), package('blent-gui', None),
                         package('normal'), package('build-helper'),
                         package('pipewire'), package('gui-only'),
                         package('dev-only'), package('dev-feature-leak'), package('blent-audio', None)]
        for p in self.packages:
            if p['name'] in rust_build.ROOTS:
                p['manifest_path'] = str(REPO / rust_build.ROOTS[p['name']])
        self.metadata = dict(packages=self.packages, workspace_members=list(rust_build.ROOTS),
                             resolve=dict(nodes=[dict(id=p['id']) for p in self.packages]))

    def command(self, args, **kwargs):
        if args[1] == 'metadata':
            return json.dumps(self.metadata)
        if args[1] == 'tree':
            return ('blent v1.0.0\nnormal v1.0.0\nbuild-helper v1.0.0\nnormal v1.0.0 (*)\n\n'
                    'blent-gui v1.0.0\nnormal v1.0.0\ngui-only v1.0.0\n')
        raise AssertionError(args)

    def test_t2834_audio_free_closure(self):
        entries = rust_graph.release_packages(REPO, sources.run)
        self.assertEqual({m for e in entries for m in e['build_manifests']},
                         {'host/Cargo.toml', 'gui/Cargo.toml'})
        self.assertFalse(any(e['package']['name'].startswith(('pipewire', 'libspa')) for e in entries))

    def test_t2831_incomplete_duplicate_and_foreign_build_roots_are_rejected(self):
        tree = self.command(['cargo', 'tree'])
        for bad in ['', tree.split('\n\n')[0], tree + '\n' + tree, tree + '\nother v1.0.0']:
            with patch.object(rust_graph, 'query', return_value=(self.metadata, bad)):
                with self.assertRaisesRegex(ValueError, 'release root'):
                    rust_graph.release_packages(REPO, sources.run)

    def test_t1281_collects_only_release_closure_with_required_features(self):
        with patch.object(sources, 'run', side_effect=self.command) as run:
            with patch.object(sources, 'copy_crate', side_effect=lambda p, *args: dict(name=p['name'])):
                result = sources.rust_sources(REPO, Path('/unused'), Path('/unused'))
        self.assertEqual({r['name'] for r in result}, {'normal', 'build-helper', 'gui-only'})
        commands = [call.args[0] for call in run.call_args_list]
        self.assertEqual(len(commands), 2)
        for command in commands:
            self.assertIn('--offline', command)
            self.assertIn('--locked', command)
            self.assertIn('blent/accessory-transport', command)
        trees = [command for command in commands if command[1] == 'tree']
        self.assertEqual(len(trees), 1)
        for command in trees:
            self.assertIn('normal,build', command)
            self.assertIn('--no-dedupe', command)
            self.assertEqual(command[-6:], rust_build.build_options())
            self.assertIn('x86_64-unknown-linux-gnu', command)
        normal = next(row for row in result if row['name'] == 'normal')
        self.assertEqual(normal['build_manifests'], ['host/Cargo.toml', 'gui/Cargo.toml'])

    def test_t2831_audio_is_a_separate_release_root(self):
        rows = rust_graph.release_packages(REPO, sources.run, audio=True)
        pipewire, = [r for r in rows if r['package']['name'] == 'pipewire']
        self.assertEqual(pipewire['build_manifests'], ['host/audio/Cargo.toml'])
        for name in ['blent', 'blent-gui']:
            tree = sources.run(['cargo', 'tree', '--offline', '--locked', '-p', name,
                                '--edges', 'normal,build', '--features', 'blent/accessory-transport'],
                               cwd=REPO)
            self.assertNotIn('pipewire v', tree)

    def test_t1463_blent_formatter_source_and_license_in_both_release_trees(self):
        selections = rust_graph.release_packages(REPO, sources.run)
        formatters = [row for row in selections if row['package']['name'] == 'hex-slice']
        self.assertEqual(len(formatters), 1)
        selection = formatters[0]
        self.assertEqual(selection['build_manifests'], ['host/Cargo.toml', 'gui/Cargo.toml'])
        formatter = selection['package']
        self.assertEqual(formatter['source'], 'workspace:adapters/h264-hex')
        self.assertEqual(formatter['version'], '0.1.5+blent.1')
        inventory = json.loads((REPO / 'licenses/camera-color/inventory.json').read_text())
        package, = (p for p in inventory['packages'] if p['name'] == formatter['name'])
        self.assertEqual(package['version'], formatter['version'])
        self.assertEqual(package['source'], formatter['source'])
        for record in package['files']:
            self.assertEqual(record['sha256'], hashlib.sha256((REPO / record['path']).read_bytes()).hexdigest())
        with tempfile.TemporaryDirectory() as tmp:
            archives = Path(tmp) / 'sources'
            archives.mkdir()
            notices = Path(tmp) / 'licenses'
            notices.mkdir()
            row = sources.copy_crate(formatter, archives, notices)
            archive, = archives.iterdir()
            self.assertEqual(row['sha256'], hashlib.sha256(archive.read_bytes()).hexdigest())
            with tarfile.open(archive) as bundle:
                for name in ('Cargo.toml', 'src/lib.rs', 'LICENSE'):
                    member = f"hex-slice-{formatter['version']}/{name}"
                    self.assertEqual(bundle.extractfile(member).read(),
                                     (REPO / 'adapters/h264-hex' / name).read_bytes())
            self.assertEqual((Path(tmp) / 'licenses' / archive.name.removesuffix('.tar.gz')
                              / 'LICENSE').read_bytes(), (REPO / 'LICENSE').read_bytes())

    def test_t1463_workspace_archive_omits_unrelated_files(self):
        selections = rust_graph.release_packages(REPO, sources.run)
        formatter, = (row['package'] for row in selections if row['package']['name'] == 'hex-slice')
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            local = root / 'working-source'
            shutil.copytree(REPO / 'adapters/h264-hex', local)
            (local / 'instrumentation.log').write_text('local-only')
            archives = root / 'archives'
            notices = root / 'notices'
            archives.mkdir()
            notices.mkdir()
            copy = dict(formatter, manifest_path=str(local / 'Cargo.toml'))
            sources.copy_crate(copy, archives, notices)
            archive, = archives.iterdir()
            with tarfile.open(archive) as bundle:
                files = {str(Path(member.name).relative_to(archive.name.removesuffix('.tar.gz')))
                         for member in bundle.getmembers() if member.isfile()}
            self.assertEqual(files, {'Cargo.toml', 'src/lib.rs', 'LICENSE'})

    def test_t1281_release_builder_uses_shared_options_and_stops_on_failure(self):
        with patch.object(rust_build.subprocess, 'run') as command:
            rust_build.build_release(REPO, audio=True)
        expected = [
            ['cargo', 'build', '--release', '--locked', '-p', 'blent', '-p', 'blent-gui',
             '-p', 'blent-audio', '--features', 'blent/accessory-transport']]
        self.assertEqual([call.args[0] for call in command.call_args_list], expected)
        for call in command.call_args_list:
            self.assertEqual(call.kwargs, dict(cwd=REPO, check=True, close_fds=False))
        failure = subprocess.CalledProcessError(1, 'cargo')
        with patch.object(rust_build.subprocess, 'run', side_effect=failure) as command:
            with self.assertRaises(subprocess.CalledProcessError):
                rust_build.build_release(REPO, audio=True)
            self.assertEqual(command.call_count, 1)
        script = (REPO / 'scripts/build-release.sh').read_text()
        self.assertIn('make build', script)
        self.assertIn('python3 packaging/appimage/rust_build.py', (REPO/'Makefile').read_text())
        self.assertNotIn('cargo build ', script)

    def test_t1281_invalid_ambiguous_or_unmatched_tree_rows_fail_closed(self):
        index = rust_graph.package_index(self.metadata)
        invalid = ['', 'normal', 'normal 1.0.0', ' normal v1.0.0', 'normal v1.0.0 garbage',
                   'absent v1.0.0', 'normal v2.0.0', '\x1b[0mnormal v1.0.0']
        for line in invalid:
            with self.subTest(line=line), self.assertRaises(ValueError):
                rust_graph.tree_package(line, index)
        index['normal', '1.0.0'].append(dict(index['normal', '1.0.0'][0], id='other-registry'))
        with self.assertRaisesRegex(ValueError, 'ambiguous'):
            rust_graph.tree_package('normal v1.0.0', index)

    def test_t1281_duplicate_metadata_and_missing_root_are_rejected(self):
        self.metadata['packages'].append(self.packages[-1])
        with self.assertRaisesRegex(ValueError, 'duplicate'):
            rust_graph.package_index(self.metadata)
        self.metadata['packages'].pop()
        with self.assertRaisesRegex(ValueError, 'unique workspace'):
            rust_graph.root_package(self.metadata, REPO, 'missing/Cargo.toml')
        self.metadata['workspace_members'].remove('blent')
        with self.assertRaisesRegex(ValueError, 'unique workspace'):
            rust_graph.root_package(self.metadata, REPO, 'host/Cargo.toml')

    def test_t1281_empty_wrong_root_and_external_path_graphs_are_rejected(self):
        for tree in ['', 'normal v1.0.0\n', 'blent-gui v1.0.0\n']:
            with self.subTest(tree=tree), self.assertRaisesRegex(ValueError, 'release root'):
                rust_graph.select_tree(self.metadata, tree, self.packages[0])
        self.packages[2]['source'] = None
        with self.assertRaisesRegex(ValueError, 'external path dependency'):
            rust_graph.select_tree(self.metadata, 'blent v1.0.0\nnormal v1.0.0\n', self.packages[0])

    def test_t1281_metadata_change_between_builds_is_not_silently_merged(self):
        result = {}
        rust_graph.merge_packages(result, [self.packages[2]], 'host/Cargo.toml')
        changed = dict(self.packages[2], source='different-registry')
        with self.assertRaisesRegex(ValueError, 'changed between release queries'):
            rust_graph.merge_packages(result, [changed], 'gui/Cargo.toml')

    def test_t1281_deduplicates_shared_and_repeated_edges_with_bounded_permutations(self):
        for names in itertools.permutations(['normal', 'build-helper', 'gui-only']):
            tree = 'blent v1.0.0 (/path with spaces)\n'
            tree += ''.join(f'{name} v1.0.0\n{name} v1.0.0 (*)\n' for name in names)
            result = list(rust_graph.select_tree(self.metadata, tree, self.packages[0]))
            self.assertEqual({p['name'] for p in result}, set(names))
            self.assertEqual(len(result), 3)


class CargoResolverTest(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix='blent-cargo-graph-')
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)

    def crate(self, name, manifest=''):
        path = self.root / name
        (path / 'src').mkdir(parents=True)
        (path / 'src/lib.rs').write_text('')
        (path / 'Cargo.toml').write_text(f'[package]\nname="{name}"\nversion="1.0.0"\nedition="2021"\n' + manifest)

    def run_cargo(self, args, **kwargs):
        return subprocess.run(args, check=True, capture_output=True, text=True, **kwargs).stdout

    def test_t1281_real_cargo_excludes_dev_feature_unification(self):
        (self.root / 'Cargo.toml').write_text('[workspace]\nresolver="2"\nmembers=["blent","blent-gui","common","blent-audio","build-helper","dev-only","optional"]\n')
        self.crate('blent', '''[features]
accessory-transport=[]
[dependencies]
common={path="../common"}
[build-dependencies]
build-helper={path="../build-helper"}
[dev-dependencies]
dev-only={path="../dev-only"}
''')
        self.crate('common', '''[features]
extra=["dep:optional"]
[dependencies]
optional={path="../optional",optional=true}
''')
        self.crate('dev-only', '[dependencies]\ncommon={path="../common",features=["extra"]}\n')
        for name in ['blent-gui', 'blent-audio', 'build-helper', 'optional']:
            self.crate(name)
        self.run_cargo(['cargo', 'generate-lockfile', '--offline'], cwd=self.root)
        metadata, tree = rust_graph.query(self.root, self.run_cargo, audio=True)
        index = rust_graph.package_index(metadata)
        names = {rust_graph.tree_package(line, index)['name'] for line in tree.splitlines() if line}
        self.assertEqual(names, {'blent', 'blent-gui', 'common', 'blent-audio', 'build-helper'})
        common_id = next(p['id'] for p in metadata['packages'] if p['name'] == 'common')
        common = next(node for node in metadata['resolve']['nodes'] if node['id'] == common_id)
        self.assertIn('extra', common['features'])
