#!/usr/bin/env python3
"""T497: gate Linux Rust and retain foreign-platform gaps in a separate full report."""
import argparse
import json
from pathlib import Path

from inventory import module_path, path_records
from rust_platform import guarded
from report import ROOT, collect, coverage_report, publish, validate_snapshot
from readers import lcov

SCOPES = ['common/src/', 'host/src/', 'host/audio/src/', 'gui/src/', 'adapters/h264-hex/src/']

def platform_inventory(root, manifest, platform="linux"):
    references, functions = {}, set()
    paths = (Path(name) for name in manifest['sources'] if Path(name).suffix == '.rs')
    for path, nodes in path_records(root, paths):
        for node in nodes:
            record_node(root, path, node, references, functions, platform)
    foreign = set()
    while True:
        found = {path for path, owners in references.items()
                 if all(explicit or source in foreign for source, explicit in owners)}
        if found <= foreign:
            return foreign, functions
        foreign.update(found)


def record_node(root, path, node, references, functions, platform="linux"):
    if node.kind == 'function' and guarded(node, platform):
        functions.add((str(path), node.first))
    if node.kind == 'module':
        destination = module_path(root, path, node)
        if destination is not None:
            references.setdefault(str(destination.relative_to(root.resolve())), []).append((str(path), guarded(node, platform)))


def reports(root, manifest, data):
    rows = collect(manifest, data, ([], {}), SCOPES)
    files, functions = platform_inventory(root, manifest)
    foreign = [row for row in rows if row['file'] in files or (row['file'], row['line']) in functions]
    linux = [row for row in rows if row not in foreign]
    if not linux:
        raise ValueError('Linux Rust coverage scope is empty')
    if any(row['total'] for row in foreign):
        raise ValueError('Non-Linux counters were supplied to a Linux collection')
    return coverage_report(rows, ['all Rust application platforms']), coverage_report(linux, ['Linux Rust applications']), foreign


def run(manifest_path, paths, directory):
    manifest = json.loads(manifest_path.read_text())
    validate_snapshot(ROOT, manifest)
    data = {}
    for path in paths:
        lcov(path, ROOT, data)
    full, linux, foreign = reports(ROOT, manifest, data)
    directory.mkdir(parents=True, exist_ok=True)
    linux['unavailable_platform'] = dict(platform='non-Linux', todo='T493/T497/T583', functions=len(foreign))
    publish(directory/'all-platforms.json', full, show_summary=False)
    publish(directory/'linux.json', linux)
    print(f'Non-Linux functions remain visible in all-platforms.json: {len(foreign)}')
    print('Linux PASS' if linux['passes'] else 'Linux FAIL: uncovered or unmeasured functions remain')
    return int(not linux['passes'])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--manifest', type=Path, required=True)
    parser.add_argument('--lcov', type=Path, action='append', required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    return run(args.manifest, args.lcov, args.output)


if __name__ == '__main__':
    raise SystemExit(main())
