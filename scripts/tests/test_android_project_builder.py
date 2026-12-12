"""T2261: shared Android project assembly preserves receiver and provenance contracts."""
import importlib.util
import json
import hashlib
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / 'scripts/benchmarks'))
import android_project as builder
POWER_SPEC = importlib.util.spec_from_file_location('power_project', ROOT / 'scripts/benchmarks/power-project.py')
POWER = importlib.util.module_from_spec(POWER_SPEC)
POWER_SPEC.loader.exec_module(POWER)


class AndroidProjectBuilderTests(unittest.TestCase):
    def test_t2261_receiver_builder_keeps_packages_files_and_handler_policies(self):
        cases = [('CapabilityReportReceiver.kt', 'com.blent.benchmark', 'capabilities.json', 'Exception'),
                 ('AudioQueueReceiver.kt', 'com.blent.benchmark', 'audio-queue.json', 'Exception'),
                 ('CameraProbeReceiver.kt', 'com.blent.benchmark', 'camera.json', 'Throwable'),
                 ('WorkerAcceptanceReceiver.kt', 'com.blent', 'workers.json', 'Throwable')]
        for filename, package, output, catch_type in cases:
            with self.subTest(filename=filename), tempfile.TemporaryDirectory() as temporary:
                project = builder.prepare_project(Path(temporary) / 'probe', 'com.blent.probe')
                receiver = builder.add_receiver(project, filename, package)
                source = (ROOT / 'scripts/benchmarks' / builder.RECEIVERS[filename]).read_bytes()
                self.assertEqual(receiver.read_bytes(), source)
                self.assertIn(f'android:name="{package}.{filename[:-3]}"',
                              (project / 'app/src/main/AndroidManifest.xml').read_text())
                base = builder.receiver_base_path(project, package)
                hosted_base = ROOT / 'scripts/benchmarks/android-worker-tests/BenchmarkReceiverBase.kt'
                self.assertEqual(base.read_bytes(), hosted_base.read_bytes())
                self.assertEqual(base.read_text().count('active.add(javaClass)'), 1)
                self.assertIn(f'"{output}"', receiver.read_text())
                self.assertIn(f'catch (error: {catch_type})', receiver.read_text())
                if filename == 'WorkerAcceptanceReceiver.kt':
                    self.assertIn('"death-link" -> "death-link.json"', receiver.read_text())
                    self.assertIn('"replacement" -> "replacement.json"', receiver.read_text())

    def test_t2261_source_copy_and_build_modes_remain_explicit(self):
        with tempfile.TemporaryDirectory() as temporary:
            project = Path(temporary) / 'probe'
            builder.prepare_project(project, 'com.blent.probe')
            with patch.object(builder, 'source', return_value='package com.blent\n'):
                copied = builder.add_sources(project, ['One.kt'], 'abc123')
            self.assertEqual(copied, {'One.kt': 'package com.blent\n'})
            self.assertEqual((project / 'originals/One.kt').read_text(), 'package com.blent\n')
            self.assertEqual((project / 'app/src/main/java/One.kt').read_text(), 'package com.blent\n')
            with patch.object(builder.subprocess, 'run') as run:
                apk = builder.assemble(project, offline=True, no_daemon=True)
                self.assertEqual(run.call_args.args[0][-3:], ['--offline', '--no-daemon', ':app:assembleDebug'])
                builder.assemble(project)
                self.assertNotIn('--offline', run.call_args.args[0])
                self.assertNotIn('--no-daemon', run.call_args.args[0])
            self.assertEqual(apk, project / 'app/build/outputs/apk/debug/app-debug.apk')

    def test_t2261_provenance_keeps_named_result_and_hashes_apk(self):
        with tempfile.TemporaryDirectory() as temporary:
            project = Path(temporary)
            apk = project / 'app/build/outputs/apk/debug/app-debug.apk'
            apk.parent.mkdir(parents=True)
            apk.write_bytes(b'fixture apk')
            metadata = dict(package='com.blent.probe', sources={'One.kt': 'digest'})
            self.assertEqual(builder.provenance(project, 'capability-provenance.json', metadata), apk)
            result = json.loads((project / 'capability-provenance.json').read_text())
            self.assertEqual(result['apk_sha256'], hashlib.sha256(b'fixture apk').hexdigest())
            self.assertEqual(result['sources'], {'One.kt': 'digest'})

    def test_t2261_power_probe_uses_shared_project_and_provenance_steps(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            image = root / 'static.png'
            image.write_bytes(b'owned test image')
            project = root / 'power'
            POWER.prepare(project, image)
            manifest = (project / 'app/src/main/AndroidManifest.xml').read_text()
            provenance = json.loads((project / 'provenance.json').read_text())
            self.assertIn('Blent power control', manifest)
            self.assertEqual((project / 'app/src/main/assets/static.png').read_bytes(), image.read_bytes())
            self.assertNotIn('apk_sha256', provenance)
            self.assertEqual(provenance['sources']['app/src/main/assets/static.png'],
                             hashlib.sha256(image.read_bytes()).hexdigest())


if __name__ == '__main__':
    unittest.main()
