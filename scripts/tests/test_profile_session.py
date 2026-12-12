"""T624: temporary APK lifecycle cannot replace or remove production data."""
import importlib.util
from pathlib import Path
import signal
import subprocess
import sys
import unittest
from unittest.mock import Mock, patch

PATH = Path(__file__).resolve().parents[1] / 'benchmarks/probe_install.py'
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'benchmarks'))
SPEC = importlib.util.spec_from_file_location('profile_session', PATH)
SESSION = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(SESSION)
PROFILE = 'io.github.geraldo_netto.blent.profile'
BADGING = f"package: name='{PROFILE}' versionCode='12'\n"


def session(adb, package, apk, workload):
    with SESSION.installed(adb, package, apk):
        workload()


class ProfileSessionTests(unittest.TestCase):
    def test_t2273_generated_probe_packages_are_owned_only_for_the_workload(self):
        packages = ['com.blent.audiobench.baseline', 'com.blent.audiobench.candidate',
                    'com.blent.camerabench', 'com.blent.capabilitybench.baseline',
                    'com.blent.capabilitybench.candidate', 'com.blent.decoderbench.candidate',
                    'com.blent.decoderbench.baseline', 'com.blent.isolationprobe', 'com.blent.workertest']
        for package in packages:
            with self.subTest(package=package):
                SESSION.validate_apk(package, f"package: name='{package}' versionCode='1'")
                adb = Mock(return_value='package:' + package)
                with self.assertRaises(ValueError):
                    session(adb, package, 'probe.apk', Mock())
                self.assertEqual(adb.call_count, 1)
                adb = Mock(return_value='')
                with self.assertRaises(KeyboardInterrupt):
                    session(adb, package, 'probe.apk', Mock(side_effect=KeyboardInterrupt))
                self.assertEqual(adb.call_args_list[-1].args, ('uninstall', package))

    def test_t624_rejects_production_unknown_and_launcher_apks(self):
        for package, report in [
            ('io.github.geraldo_netto.blent', BADGING), ('other.app', BADGING),
            (PROFILE, BADGING.replace(PROFILE, 'io.github.geraldo_netto.blent')),
            (PROFILE, BADGING + "launchable-activity: name='com.blent.MainActivity'\n"),
            (PROFILE, BADGING * 2), (PROFILE, ''),
        ]:
            with self.subTest(package=package, report=report), self.assertRaises(ValueError):
                SESSION.validate_apk(package, report)
        SESSION.validate_apk(PROFILE, BADGING)

    def test_t1990_current_disposable_badging_admits_only_the_probe_launcher(self):
        # aapt2 36.0.0 `dump badging` of the current profile APK (2026-12-03).
        current = ("package: name='{package}' versionCode='12' versionName='1.2.3' platformBuildVersionName='14' "
                   "platformBuildVersionCode='34' compileSdkVersion='34' compileSdkVersionCodename='14'\n"
                   "launchable-activity: name='com.blent.AoaProbeActivity'  label='Blent USB Probe' icon=''\n")
        for package in sorted(SESSION.PACKAGES):
            with self.subTest(package=package):
                SESSION.validate_apk(package, current.format(package=package))
        report = current.format(package=PROFILE)
        main = "launchable-activity: name='com.blent.MainActivity'  label='Blent' icon=''\n"
        for rejected in [report + main, report.replace('com.blent.AoaProbeActivity', 'com.blent.MainActivity'),
                         report.replace('com.blent.AoaProbeActivity', 'other.app.AoaProbeActivity'),
                         report.replace('com.blent.AoaProbeActivity', 'com.blent.AoaProbeActivity2'),
                         report.replace("name='com.blent.AoaProbeActivity'", "name=''")]:
            with self.subTest(rejected=rejected), self.assertRaises(ValueError):
                SESSION.validate_apk(PROFILE, rejected)

    def test_t624_cleanup_after_success_failure_and_interruption(self):
        for failure in [None, RuntimeError('failed workload'), KeyboardInterrupt(), SystemExit(143)]:
            with self.subTest(failure=failure):
                adb = Mock(return_value='')
                workload = Mock(side_effect=failure)
                try:
                    session(adb, PROFILE, 'test.apk', workload)
                except BaseException as error:
                    self.assertIs(error, failure)
                self.assertEqual(adb.call_args_list[-1].args, ('uninstall', PROFILE))
                self.assertEqual(adb.call_args_list[1].args, ('install', 'test.apk'))
                self.assertFalse(any('io.github.geraldo_netto.blent' in call.args for call in adb.call_args_list))
                workload.assert_called_once_with()

    def test_t624_does_not_claim_existing_package_or_production(self):
        for package in [PROFILE, 'io.github.geraldo_netto.blent']:
            adb, workload = Mock(return_value='package:' + package), Mock()
            with self.assertRaises(ValueError):
                session(adb, package, 'test.apk', workload)
            self.assertFalse(any(call.args[0] in ('install', 'uninstall') for call in adb.call_args_list))
            workload.assert_not_called()

    def test_t624_failed_install_still_cleans_partial_install(self):
        adb = Mock(side_effect=['', subprocess.CalledProcessError(1, 'adb'), 'Success'])
        workload = Mock()
        with self.assertRaises(subprocess.CalledProcessError):
            session(adb, PROFILE, 'test.apk', workload)
        self.assertEqual(adb.call_args_list[-1].args, ('uninstall', PROFILE))
        workload.assert_not_called()

    def test_t2273_racing_existing_install_never_gets_uninstalled(self):
        conflict = subprocess.CalledProcessError(1, 'adb', output='Failure [INSTALL_FAILED_ALREADY_EXISTS]')
        adb = Mock(side_effect=['', conflict])
        with self.assertRaises(subprocess.CalledProcessError):
            session(adb, PROFILE, 'probe.apk', Mock())
        self.assertEqual(adb.call_count, 2)

    def test_t624_signal_handler_raises_and_restores_handlers(self):
        original = signal.getsignal(signal.SIGTERM)
        with self.assertRaises(SystemExit):
            with SESSION.interruptible():
                signal.getsignal(signal.SIGTERM)(signal.SIGTERM, None)
        self.assertIs(signal.getsignal(signal.SIGTERM), original)

    def test_t624_interruption_reaps_workload_before_uninstall(self):
        child = Mock(pid=419, returncode=None)
        child.wait.side_effect = [KeyboardInterrupt(), 0]
        with patch.object(SESSION.owned, 'start', return_value=child), \
                patch('os.waitid', return_value=object()), patch('os.killpg') as signals:
            with self.assertRaises(KeyboardInterrupt):
                SESSION.run_workload(['test'])
        self.assertEqual([call.args for call in signals.call_args_list],
                         [(419, signal.SIGTERM), (419, signal.SIGKILL)])
        self.assertEqual(child.wait.call_count, 2)


if __name__ == '__main__':
    unittest.main()
