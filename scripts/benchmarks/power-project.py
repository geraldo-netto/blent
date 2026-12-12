#!/usr/bin/env python3
"""T388: generate a separate static-control APK project without streaming work."""
import argparse
import hashlib
from pathlib import Path
import shutil
import android_project as builder


def prepare(directory, image):
    directory = builder.prepare_project(directory, 'com.blent.powercontrol', 'Blent power control')
    source = directory / 'app/src/main/java'
    assets = directory / 'app/src/main/assets'
    assets.mkdir()
    shutil.copy2(Path(__file__).with_name('android-power') / 'MainActivity.kt', source / 'MainActivity.kt')
    shutil.copy2(image, assets / 'static.png')
    paths = [p for p in directory.rglob('*') if p.is_file()]
    builder.write_provenance(directory, 'provenance.json', dict(
        image_source=str(image), sources={str(p.relative_to(directory)): hashlib.sha256(p.read_bytes()).hexdigest() for p in paths}
    ))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--directory', type=Path, required=True)
    parser.add_argument('--image', type=Path, required=True)
    args = parser.parse_args()
    prepare(args.directory, args.image)


if __name__ == '__main__':
    main()
