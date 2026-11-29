"""T1355: preserve selected build inputs without adding test execution targets."""
from pathlib import Path
import sys
import unittest
sys.path.insert(0, str(Path(__file__).resolve().parents[1]/'ci'))
from cargo_test_build import artifact_command, binary_build, encoder_suite, worker_environment
import json
import tempfile


class BinaryBuildTest(unittest.TestCase):
    def test_t1357_current_compact_options_and_help_preserve_cargo_semantics(self):
        command = ['cargo', 'test', '--bins', '-pblent', '-j2', '-Fnative-encoder',
                   '-r', '-vv', '-m', 'manifest with spaces', '--timings', '--ignore-rust-version']
        self.assertEqual(binary_build(command), ['cargo', 'build', '--bins', '-p', 'blent',
            '-j', '2', '-F', 'native-encoder', '-r', '-v', '-v', '-m',
            'manifest with spaces', '--timings', '--ignore-rust-version'])
        for flag in ['-h', '--help']:
            self.assertIsNone(binary_build(['cargo', 'test', '--bins', flag]))
        self.assertEqual(binary_build(['cargo', 'test', '--bins', '-rp=blent']),
                         ['cargo', 'build', '--bins', '-r', '-p', 'blent'])

    def test_t1355_features_profile_paths_and_package_selection_survive(self):
        original = ['cargo', 'test', '--bins', '--lib', '-p', 'blent', '--features=native-encoder',
                    '--no-default-features', '--profile', 'test', '--target-dir', 'literal space',
                    '--locked', '--offline', '--no-fail-fast', 'worker', '--', '--exact']
        self.assertEqual(binary_build(original), ['cargo', 'build', '--bins', '-p', 'blent',
            '--features=native-encoder', '--no-default-features', '--profile', 'test',
            '--target-dir', 'literal space', '--locked', '--offline'])
        self.assertEqual(original[-3:], ['worker', '--', '--exact'])

    def test_t1355_other_commands_and_harness_arguments_do_not_request_builds(self):
        for command in [['cargo', 'build', '--bins'], ['cargo', 'test', '--lib'],
                        ['cargo', 'test', '--', '--bins']]:
            self.assertIsNone(binary_build(command))
        self.assertEqual(binary_build(['cargo', 'test', '--bins', '--test', 'fixture',
                                      '--example=probe', '--release']),
                         ['cargo', 'build', '--bins', '--release'])

    def test_t1355_unknown_and_incomplete_options_reject_before_build(self):
        for option in ['--unknown', '--jobs', '--profile', '--test']:
            with self.subTest(option=option), self.assertRaises(ValueError):
                binary_build(['cargo', 'test', '--bins', option])

    def test_t1815_worker_uses_only_matching_current_executable(self):
        env = {'BLENT_TEST_ENCODER_EXECUTABLE': '/stale'}
        worker_environment([json.dumps({'reason': 'build-finished'})], env)
        self.assertNotIn('BLENT_TEST_ENCODER_EXECUTABLE', env)
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'blent'
            record = dict(reason='compiler-artifact', target=dict(name='blent', kind=['bin']),
                          profile=dict(test=False), executable=str(path))
            for invalid in ['blent', str(path), directory]:
                with self.subTest(invalid=invalid), self.assertRaises(ValueError):
                    worker_environment([json.dumps(dict(record, executable=invalid))], env)
            path.touch(mode=0o600)
            with self.assertRaises(ValueError):
                worker_environment([json.dumps(record)], env)
            path.chmod(0o700)
            other = path.with_name('different')
            other.touch(mode=0o700)
            with self.assertRaises(ValueError):
                worker_environment([json.dumps(record), json.dumps(dict(record, executable=str(other)))], env)
            worker_environment([json.dumps(dict(record, profile=dict(test=True))), json.dumps(record)], env)
            self.assertEqual(env['BLENT_TEST_ENCODER_EXECUTABLE'], str(path))

    def test_t1815_json_diagnostics_and_encoder_test_selections(self):
        self.assertEqual(artifact_command(['cargo', '--message-format', 'short', '--message-format=human']),
                         ['cargo', '--message-format=json-render-diagnostics'])
        for flags in [[], ['--bins'], ['--lib', '--all-features'], ['--test=unit', '--features=inproc-encoder']]:
            self.assertFalse(encoder_suite(flags))
        for flags in [['--all-features'], ['--features=inproc-encoder', '--bin', 'blent'],
                      ['--all-targets', '--all-features']]:
            self.assertTrue(encoder_suite(flags))
