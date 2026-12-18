"""T652: mutation evidence must fail closed and keep source/process ownership."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

SCRIPTS = Path(__file__).resolve().parents[1]
sys.path[:0] = [str(SCRIPTS / 'mutation'), str(SCRIPTS)]
import evidence
from native_supervision import supervise
import run as mutation


def mutant():
    return dict(file='production.rs', span={'start': {'line': 1, 'column': 1},
                                          'end': {'line': 1, 'column': 2}}, replacement='false')


def observation(outcome='caught'):
    build = {'command': ['cargo', 'test', '--package=producer', '--no-run']}
    test = {'command': ['cargo', 'test', '--package=producer']}
    return dict(identity=evidence.identity(mutant()), outcome=outcome, phases={'Build': build, 'Test': test})


class MutationEvidenceTest(unittest.TestCase):
    def test_t652_only_complete_baselined_caught_runs_pass(self):
        result = evidence.collect([mutant()], observation('passed'), [observation()], True)
        self.assertTrue(result['passes'])
        self.assertIsNone(result['whole_project_mutation_score'])
        self.assertEqual(result['outcomes'], {'caught': 1})

    def test_t652_zero_tests_and_missing_baselines_fail(self):
        with tempfile.TemporaryDirectory() as temp:
            log = Path(temp) / 'log'
            log.write_text('test result: ok. 0 passed; 0 failed')
            self.assertEqual(mutation.generated.classify('Test', dict(status='completed', code=0), log), 'tool_error')
        for baseline in [{}, observation('tool_error')]:
            self.assertFalse(evidence.collect([mutant()], baseline, [observation()], True)['passes'])

    def test_t652_incomplete_duplicate_empty_and_unknown_results_fail(self):
        for inventory in [[], [mutant(), mutant()], [dict(mutant(), replacement='true')]]:
            self.assertFalse(evidence.collect(inventory, observation('passed'), [observation()], True)['passes'])
        for outcome in ['tool_error', 'stalled', 'cancelled', 'unknown']:
            self.assertFalse(evidence.collect([mutant()], observation('passed'), [observation(outcome)], True)['complete'])

    def test_t652_timeouts_unviable_survivors_and_tool_errors_remain_distinct(self):
        for outcome in ['unviable', 'survived', 'timeout', 'tool_error']:
            result = evidence.collect([mutant()], observation('passed'), [observation(outcome)], True)
            self.assertFalse(result['passes'])
            self.assertEqual(result['outcomes'], {outcome: 1})

    def test_t652_caught_requires_real_failed_test_after_successful_build(self):
        with tempfile.TemporaryDirectory() as temp:
            log = Path(temp) / 'log'
            log.write_text('test result: FAILED. 0 passed; 1 failed')
            for status in ['timeout', 'stalled', 'tool_error']:
                self.assertEqual(mutation.generated.classify('Test', dict(status=status), log), status)
            for exit_code in [0, -9, 1]:
                self.assertEqual(mutation.generated.classify('Test', dict(status='completed', code=exit_code), log), 'tool_error')
            self.assertEqual(mutation.generated.classify('Test', dict(status='completed', code=101), log), 'caught')
            self.assertEqual(mutation.generated.classify('Build', dict(status='completed', code=101), log), 'tool_error')
            log.write_text('error[E0308]: wrong type\n --> src/lib.rs:1:2\nerror: could not compile fixture')
            self.assertEqual(mutation.generated.classify('Build', dict(status='completed', code=101), log), 'unviable')

    def test_t671_different_or_missing_baseline_commands_never_pass(self):
        for extra in ['--package=consumer', '--all-features', '--test=integration']:
            changed = observation()
            changed['phases']['Test']['command'].append(extra)
            self.assertFalse(evidence.collect([mutant()], observation('passed'), [changed], True)['passes'])
        changed = observation()
        del changed['phases']['Build']
        self.assertFalse(evidence.collect([mutant()], observation('passed'), [changed], True)['passes'])

    def test_t671_different_package_versions_and_duplicate_arguments_fail(self):
        changed = observation()
        changed['phases']['Test']['command'] = ['cargo', 'test', '--package=producer@1.2.3', '--package=producer']
        self.assertFalse(evidence.collect([mutant()], observation('passed'), [changed], True)['passes'])

    def test_t652_missing_artifacts_never_pass(self):
        result = evidence.collect([mutant()], observation('passed'), [], False)
        self.assertFalse(result['passes'])
        self.assertFalse(result['complete'])


class MutationIsolationTest(unittest.TestCase):
    @unittest.skipUnless(sys.platform == 'linux', 'native Linux process ownership')
    def test_t652_confirmed_stall_retires_descendants_with_separate_process_groups(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            script = ('import subprocess,sys,time,pathlib; '
                      'p=subprocess.Popen([sys.executable,"-c","import time; time.sleep(30)"],'
                      'start_new_session=True); pathlib.Path("child.pid").write_text(str(p.pid)); '
                      'print("BLENT_STALLED fixture has no producer", flush=True); time.sleep(30)')
            supervise([sys.executable, '-c', script], root, dict(os.environ), root/'log', .05)
            pid = int((root/'child.pid').read_text())
            status = Path(f'/proc/{pid}/status')
            try:
                if status.exists():
                    self.assertIn('State:\tZ', status.read_text())
            finally:
                try:
                    os.kill(pid, 9)
                except ProcessLookupError:
                    pass

    @unittest.skipUnless(os.name == 'nt', 'native Windows process ownership')
    def test_t652_windows_confirmed_stall_retires_separate_group_descendants(self):
        import ctypes
        kernel = ctypes.WinDLL('kernel32', use_last_error=True)
        kernel.OpenProcess.restype = ctypes.c_void_p
        kernel.WaitForSingleObject.argtypes = [ctypes.c_void_p, ctypes.c_uint32]
        kernel.CloseHandle.argtypes = [ctypes.c_void_p]
        kernel.TerminateProcess.argtypes = [ctypes.c_void_p, ctypes.c_uint32]
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            leaf = 'import time; time.sleep(30)'
            script = ('import subprocess,sys,time,pathlib; '
                      f'p=subprocess.Popen([sys.executable,"-c",{leaf!r}], '
                      'creationflags=subprocess.CREATE_NEW_PROCESS_GROUP); '
                      'pathlib.Path("child.pid").write_text(str(p.pid)); print("BLENT_STALLED fixture has no producer", flush=True); time.sleep(30)')
            result = supervise([sys.executable, '-c', script], root, dict(os.environ),
                                     root/'log', 2)
            pid = int((root/'child.pid').read_text())
            handle = kernel.OpenProcess(0x100001, False, pid)
            try:
                self.assertEqual(result['status'], 'stalled')
                if handle:
                    self.assertEqual(kernel.WaitForSingleObject(handle, 5000), 0,
                                     'T652: descendant survived original process retirement')
            finally:
                if handle:
                    kernel.TerminateProcess(handle, 1)
                    kernel.WaitForSingleObject(handle, 5000)
                    kernel.CloseHandle(handle)

    def test_t652_snapshot_copies_working_bytes_without_ignored_builds(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp) / 'repo'
            root.mkdir()
            subprocess.run(['git', 'init', '-q', str(root)], check=True)
            (root / '.gitignore').write_text('target/\n')
            (root / 'source.rs').write_text('original')
            (root / 'target').mkdir()
            (root / 'target' / 'ignored').write_text('build cache')
            destination = Path(temp) / 'copy'
            hashes = mutation.snapshot(root, destination)
            self.assertEqual((destination / 'source.rs').read_text(), 'original')
            self.assertFalse((destination / 'target').exists())
            (destination / 'source.rs').write_text('mutation')
            self.assertTrue(mutation.unchanged(root, hashes))
            (root / 'source.rs').write_text('new source')
            self.assertFalse(mutation.unchanged(root, hashes))

    def test_t1917_checkout_match_reenumerates_the_snapshot_inventory(self):
        import workspace
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp) / 'repo'
            root.mkdir()
            subprocess.run(['git', 'init', '-q', str(root)], check=True)
            (root / '.gitignore').write_text('target/\n')
            (root / 'source.rs').write_text('original')
            (root / 'removed.rs').write_text('kept')
            subprocess.run(['git', '-C', str(root), 'add', '.'], check=True)
            hashes = mutation.snapshot(root, Path(temp) / 'copy')
            self.assertTrue(workspace.checkout_matches(root, hashes))
            (root / 'target').mkdir()
            (root / 'target' / 'ignored.rs').write_text('build output')
            self.assertTrue(workspace.checkout_matches(root, hashes), 'T1917: ignored output changed the inventory')
            (root / 'added.rs').write_text('new nonignored input')
            self.assertFalse(workspace.checkout_matches(root, hashes), 'T1917: added source matched')
            (root / 'added.rs').unlink()
            (root / 'removed.rs').unlink()
            self.assertFalse(workspace.checkout_matches(root, hashes), 'T1917: deleted source matched')
            (root / 'removed.rs').write_text('kept')
            self.assertTrue(workspace.checkout_matches(root, hashes))

    def test_t652_profiles_reject_foreign_platform(self):
        with self.assertRaises(ValueError):
            mutation.profile('windows-autostart', 'linux')
        with self.assertRaises(ValueError):
            mutation.profile('linux-autostart', 'win32')

    def test_t1861_generator_only_lists_edits_and_never_owns_test_execution(self):
        selected = mutation.profile('usb', sys.platform)
        actual = mutation.command(selected)
        self.assertNotIn('--timeout', actual)
        self.assertNotIn('--build-timeout', actual)
        self.assertTrue({'--list', '--json', '--diff'}.issubset(actual))

    def test_t652_shared_video_includes_consumer_tests(self):
        selected = mutation.profile('shared-video', sys.platform)
        phases = mutation.generated.commands(selected)
        self.assertEqual(selected['test_packages'], ['blent-config', 'blent'])
        for command in phases.values():
            self.assertIn('--package=blent', command)
            self.assertIn('--package=blent-config', command)
            self.assertIn('--bins', command)
        self.assertIn('media::', phases['Test'])
        self.assertIn('t438_', phases['Test'])

    def test_t671_consumer_packages_are_explicit_baseline_arguments(self):
        selected = dict(packages=['producer'], test_packages=['producer', 'consumer'],
                        files=['source.rs'], cargo_args=['--lib'])
        for command in mutation.generated.commands(selected).values():
            for package in selected['test_packages']:
                self.assertIn('--package=' + package, command)

    def test_t652_confirmed_stall_and_missing_executable_are_not_caught(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            command = [sys.executable, '-c', 'print("BLENT_STALLED no remaining producer", flush=True)']
            result = supervise(command, root, dict(os.environ), root/'stall.log', .1)
            self.assertEqual(result['status'], 'stalled')
            result = supervise([str(root/'missing')], root, dict(os.environ), root/'error.log', 1)
            self.assertEqual(result['status'], 'tool_error')

    def test_t652_positive_bounded_inputs_and_no_in_place_command(self):
        for value in ['0', '-1', '-2147483648']:
            with self.assertRaises(argparse.ArgumentTypeError):
                mutation.positive(value)
        selected = mutation.profile('usb', sys.platform)
        command = mutation.command(selected)
        self.assertIn('--list', command)
        self.assertNotIn('--in-place', command)
        self.assertIn('--locked', mutation.generated.commands(selected)['Test'])


if __name__ == '__main__':
    unittest.main()
