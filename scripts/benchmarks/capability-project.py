#!/usr/bin/env python3
"""Build an isolated, shell-only metadata benchmark using cached dependencies."""
import argparse
import hashlib
from pathlib import Path
import shutil
import android_project as builder

ROOT = Path(__file__).resolve().parents[2]


def prepare(args):
    directory = builder.prepare(args.directory, args.package, args.revision)
    shutil.copy2(ROOT / 'android/local.properties', directory / 'local.properties')
    builder.add_receiver(directory, 'CapabilityReportReceiver.kt', 'com.blent.benchmark')
    return directory


def provenance(directory, args):
    originals = directory / 'originals'
    sources = {p.name: hashlib.sha256(p.read_bytes()).hexdigest() for p in originals.glob('*.kt')}
    receiver = directory / 'app/src/main/java/CapabilityReportReceiver.kt'
    result = dict(revision=args.revision or 'working-tree', package=args.package, sources=sources,
                  benchmark_sha256=hashlib.sha256(receiver.read_bytes()).hexdigest(),
                  receiver_base_sha256=hashlib.sha256(builder.receiver_base_path(directory, 'com.blent.benchmark').read_bytes()).hexdigest(), offline=True)
    return builder.provenance(directory, 'capability-provenance.json', result)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--directory', type=Path, required=True)
    parser.add_argument('--package', choices=['com.blent.capabilitybench.baseline', 'com.blent.capabilitybench.candidate'], required=True)
    parser.add_argument('--revision')
    args = parser.parse_args()
    if args.revision:
        args.revision = builder.resolve_revision(args.revision)
    directory = prepare(args)
    builder.assemble(directory, offline=True, no_daemon=True)
    print(provenance(directory, args))


if __name__ == '__main__':
    main()
