#!/usr/bin/env python3
"""Offline disposable native acceptance app using production worker IPC/ownership."""
import argparse
import hashlib
from pathlib import Path
import shutil
import android_project as builder

ROOT = Path(__file__).resolve().parents[2]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--directory', type=Path, required=True)
    args = parser.parse_args()
    directory = args.directory.resolve()
    directory.mkdir()
    android = directory / 'android'
    (android / 'app/src/main').mkdir(parents=True)
    for name in ['build.gradle.kts', 'settings.gradle.kts', 'gradle.properties', 'local.properties']:
        shutil.copy2(ROOT / 'android' / name, android / name)
    shutil.copytree(ROOT / 'android/gradle', android / 'gradle')
    shutil.copytree(ROOT / 'android/app/src/main', android / 'app/src/main', dirs_exist_ok=True)
    for name in ['build.gradle.kts', 'proguard-rules.pro']:
        shutil.copy2(ROOT / 'android/app' / name, android / 'app' / name)
    build = android / 'app/build.gradle.kts'
    build.write_text(build.read_text().replace('applicationId = "io.github.geraldo_netto.blent"', 'applicationId = "com.blent.workertest"'))
    sources = {str(p.relative_to(ROOT)): hashlib.sha256(p.read_bytes()).hexdigest() for p in (ROOT / 'android/app/src/main').rglob('*') if p.is_file()}
    native = android / 'app/src/main/java/com/blent/MediaWorkerService.kt'
    original = 'LocalMediaRuns.create(this, task, surface, report)'
    assert native.read_text().count(original) == 1
    native.write_text(native.read_text().replace(original, 'WorkerAcceptanceFactory.create(this, task, surface, report)'))
    for path in (ROOT / 'scripts/benchmarks/android-worker-tests').glob('*.kt'):
        sources[str(path.relative_to(ROOT))] = hashlib.sha256(path.read_bytes()).hexdigest()
        if path.name not in {'WorkerAcceptanceReceiver.kt', 'BenchmarkReceiverBase.kt'}:
            shutil.copy2(path, android / 'app/src/main/java/com/blent' / path.name)
    builder.add_receiver(android, 'WorkerAcceptanceReceiver.kt', 'com.blent')
    builder.assemble(android, offline=True, no_daemon=True)
    result = dict(package="com.blent.workertest", offline=True, sources=sources,
                  factory_substitution='MediaWorkerService.createRun only: production IPC/supervision unchanged; fake native holds/death for a test credential, stock native metadata otherwise')
    apk = android / 'app/build/outputs/apk/debug/app-debug.apk'
    print(builder.provenance(directory, 'worker-provenance.json', result, apk))


if __name__ == '__main__':
    main()
