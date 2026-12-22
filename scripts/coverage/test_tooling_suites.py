"""T2842: script coverage runs each regular Python suite once per configuration."""
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

import script_check
import tooling_suites

ROOT = Path(__file__).resolve().parents[2]

TOOLING = '''
fn direct() {
    let output = Command::new("python3")
        .arg(repo().join("scripts/tests/test_alpha.py"))
        .output()
        .unwrap();
}
fn partial(pattern: &str) {
    let output = Command::new("python3")
        .arg(repo().join("scripts/tests/test_partial.py"))
        .args(["-k", pattern])
        .output()
        .unwrap();
}
fn pattern() {
    let output = Command::new("python3")
        .args(["-m", "unittest", "discover", "-s"])
        .arg(repo().join("scripts/tests"))
        .args(["-p", "test_codec*.py"])
        .output()
        .unwrap();
}
fn looped() {
    for name in [
        "test_beta.py",
        "test_gamma.py",
    ] {
        let output = Command::new("python3")
            .arg(repo().join("scripts/tests").join(name))
            .status()
            .unwrap();
    }
}
'''


class ToolingSuitesTest(unittest.TestCase):
    def test_t2842_whole_module_invocations_are_owned_and_partial_runs_are_not(self):
        available = ['test_alpha.py', 'test_beta.py', 'test_codec_a.py', 'test_codec_b.py',
                     'test_gamma.py', 'test_partial.py', 'test_remaining.py']
        owned = tooling_suites.owned_modules(TOOLING, available)
        self.assertEqual(owned, {'test_alpha.py', 'test_beta.py', 'test_gamma.py',
                                 'test_codec_a.py', 'test_codec_b.py'})

    def test_t2842_direct_module_without_entry_point_fails_closed(self):
        with tempfile.TemporaryDirectory() as name:
            tests = Path(name)
            (tests/'test_alpha.py').write_text('import unittest\nclass A(unittest.TestCase): pass\n')
            with self.assertRaisesRegex(ValueError, 'test_alpha.py.*unittest.main'):
                tooling_suites.require_entry_points(TOOLING, tests)

    def test_t2842_repository_owned_modules_exist_and_run_standalone(self):
        tests = ROOT/'scripts/tests'
        owned = tooling_suites.repository_owned(ROOT)
        self.assertGreater(len(owned), 20)
        self.assertNotIn('test_release.py', owned)
        for name in owned:
            self.assertTrue((tests/name).is_file(), name)

    def test_t2842_coverage_commands_skip_tooling_owned_suites(self):
        commands = list(script_check.commands(ROOT))
        self.assertFalse([command for command in commands if str(ROOT/'scripts/tests') in command],
                         'T2842 scripts/tests is rediscovered in full')
        self.assertIn(['python3', str(ROOT/'scripts/coverage/tooling_suites.py'), str(ROOT)], commands)

    def test_t2842_remaining_runner_excludes_owned_modules_and_propagates_failures(self):
        with tempfile.TemporaryDirectory() as name:
            root = Path(name)
            tests = root/'scripts/tests'
            tests.mkdir(parents=True)
            (root/'host/tests').mkdir(parents=True)
            (root/'host/tests/tooling.rs').write_text(TOOLING)
            entry = '\nif __name__ == "__main__":\n    unittest.main()\n'
            for module in ['test_alpha', 'test_beta', 'test_gamma']:
                (tests/(module + '.py')).write_text(
                    'import unittest\nclass T(unittest.TestCase):\n'
                    '    def test_owned(self): self.fail("T2842 owned suite ran twice")\n' + entry)
            (tests/'test_partial.py').write_text(
                'import unittest\nclass T(unittest.TestCase):\n    def test_kept(self): pass\n')
            (tests/'test_remaining.py').write_text(
                'import unittest, sibling\nclass T(unittest.TestCase):\n'
                '    def test_kept(self): self.assertEqual(sibling.VALUE, 1)\n')
            (tests/'sibling.py').write_text('VALUE = 1\n')
            runner = [sys.executable, str(ROOT/'scripts/coverage/tooling_suites.py'), str(root)]
            passed = subprocess.run(runner, capture_output=True, text=True)
            self.assertEqual(passed.returncode, 0, passed.stderr)
            self.assertIn('Ran 2 tests', passed.stderr)
            (tests/'test_remaining.py').write_text(
                'import unittest\nclass T(unittest.TestCase):\n    def test_kept(self): self.fail("x")\n')
            failed = subprocess.run(runner, capture_output=True, text=True)
            self.assertEqual(failed.returncode, 1, failed.stderr)
            (tests/'test_broken.py').write_text('import missing_module_t2842\n')
            (tests/'test_remaining.py').write_text(
                'import unittest\nclass T(unittest.TestCase):\n    def test_kept(self): pass\n')
            broken = subprocess.run(runner, capture_output=True, text=True)
            self.assertEqual(broken.returncode, 1, broken.stderr)
            self.assertIn('missing_module_t2842', broken.stderr)


if __name__ == '__main__':
    unittest.main()
