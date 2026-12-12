#!/usr/bin/env python3
"""Build a separate device replay APK from exact production decoder sources."""
import argparse
import hashlib
from pathlib import Path
import android_project as builder


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--directory', type=Path, required=True)
    parser.add_argument('--package', required=True, choices=['com.blent.decoderbench.baseline', 'com.blent.decoderbench.candidate'])
    parser.add_argument('--revision', help='immutable git revision; default: working tree')
    args = parser.parse_args()
    revision = builder.resolve_revision(args.revision)
    directory = builder.prepare(args.directory, args.package, revision)
    apk = builder.assemble(directory)
    sources = {str(path.relative_to(directory)): hashlib.sha256(path.read_bytes()).hexdigest()
               for path in directory.rglob('*.kt') if 'build' not in path.relative_to(directory).parts}
    builder.provenance(directory, 'provenance.json', dict(revision=revision or 'working-tree',
                        package=args.package, sources=sources))
    print(apk)


if __name__ == '__main__':
    main()
