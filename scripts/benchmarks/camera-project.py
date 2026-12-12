#!/usr/bin/env python3
"""Build shell-only synthetic Surface encoder probe offline; never opens a camera."""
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
    args.package = 'com.blent.camerabench'
    args.revision = None
    directory = builder.prepare(args.directory, args.package, args.revision)
    shutil.copy2(ROOT / 'android/local.properties', directory / 'local.properties')
    sources = {}
    for source in (ROOT / 'scripts/benchmarks/android-camera').glob('*.kt'):
        shutil.copy2(source, directory / 'app/src/main/java' / source.name)
        sources[source.name] = hashlib.sha256(source.read_bytes()).hexdigest()
    builder.add_receiver(directory, 'CameraProbeReceiver.kt', 'com.blent.benchmark')
    builder.assemble(directory, offline=True, no_daemon=True)
    result = dict(offline=True, sources=sources,
                  receiver_base_sha256=hashlib.sha256(builder.receiver_base_path(directory, 'com.blent.benchmark').read_bytes()).hexdigest(),
                  camera_capture_sha256=hashlib.sha256((ROOT / 'android/app/src/main/java/com/blent/CameraCapture.kt').read_bytes()).hexdigest())
    apk = builder.provenance(directory, 'camera-provenance.json', result)
    print(apk)


if __name__ == '__main__':
    main()
