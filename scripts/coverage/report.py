#!/usr/bin/env python3
"""T497: snapshot sources before measuring, then enforce 80% for every function."""
import argparse
from collections import Counter
from dataclasses import asdict
import subprocess
import json
from pathlib import Path

from kotlin_inventory import functions as kotlin_functions
from kotlin_inline import unmeasured_bodies, require_body_counters
from kotlin_report import assign_methods, function_key, function_result, read as read_kotlin
from model import MINIMUM_PERCENT, Function, fingerprint, result, verify_sources
import readers

ROOT = Path(__file__).resolve().parents[2]


def sources(root):
    from inventory import coverage_source, source_files
    return sorted(path for path in source_files(root) if coverage_source(path))


def build_source_paths(root):
    from inventory import source_files
    # Rust test/example/benchmark modules can be compiled into measured objects.
    # Fingerprinting their inputs does not make their functions threshold owners.
    return sorted(path for path in source_files(root) if path.suffix == '.rs')


def validate_build_sources(root, hashes):
    if not isinstance(hashes, dict) or set(hashes) != {str(path) for path in build_source_paths(root)}:
        raise ValueError('Rust build source inventory changed after coverage began')
    verify_sources(root, hashes)


def snapshot(root):
    from inventory import coverage_source, fixture, owned_functions
    paths = sources(root)
    functions = [function for function in owned_functions(root) if coverage_source(Path(function.file))]
    kotlin = [root / path for path in paths if path.suffix in {'.kt', '.kts'} and not fixture(path)]
    functions.extend(kotlin_functions(root, kotlin))
    build_sources = {str(path): fingerprint(root / path) for path in build_source_paths(root)}
    return source_snapshot(root, paths, functions, build_sources=build_sources)


def source_snapshot(root, paths, functions, **fields):
    return dict(version=1, sources={str(path): fingerprint(root / path) for path in paths},
                functions=[asdict(function) for function in functions], **fields)


def validate_inventory(root, manifest, paths):
    if manifest['version'] != 1:
        raise ValueError('unsupported coverage manifest')
    if set(manifest['sources']) != {str(path) for path in paths}:
        raise ValueError('source inventory changed after coverage began')
    verify_sources(root, manifest['sources'])


def validate_snapshot(root, manifest):
    validate_inventory(root, manifest, sources(root))
    if 'build_sources' in manifest:
        validate_build_sources(root, manifest['build_sources'])


def native_lines(args, root):
    data = {}
    for path in args.lcov:
        readers.lcov(path, root, data, args.prefix)
    for path in args.python_json:
        readers.python_json(path, root, data, args.prefix)
    for directory in args.gcov:
        for path in sorted(directory.rglob('*.gcov.json.gz')):
            readers.gcov_json(path, root, data, args.prefix)
    return data


def selected(function, scopes):
    return not scopes or any(function.file.startswith(scope) for scope in scopes)


def inline_body(function, native, kotlin_lines):
    # Inline code has no independent method; its owner retains those counters.
    # An entirely missing file provides no evidence for inferring inlining.
    return (function.language == 'kotlin' and function.name == '<lambda>'
            and not native and function.file in kotlin_lines)


def collect(manifest, data, kotlin, scopes, python_calls=frozenset()):
    rows = []
    methods, kotlin_lines = kotlin
    functions = [Function(**entry) for entry in manifest['functions']]
    assigned = assign_methods([function for function in functions if function.language in {'java', 'kotlin'}], methods)
    gaps = unmeasured_bodies(functions, assigned, function_key)
    for function in functions:
        if not selected(function, scopes):
            continue
        native = assigned.get(function_key(function), [])
        if inline_body(function, native, kotlin_lines) and function_key(function) not in gaps:
            continue
        rows.append(measured_row(function, native, data, kotlin_lines,
                                 gaps.get(function_key(function), []), python_calls))
    if not rows:
        raise ValueError('coverage scope contains no maintained functions')
    return rows


def measured_row(function, native, data, kotlin_lines, gaps, python_calls):
    row = function_result(function, native, kotlin_lines) if function.language in {'java', 'kotlin'} else result(function, data)
    if gaps:
        require_body_counters(row, gaps)
    if function.language == 'python':
        require_invocation(row, function, python_calls)
    return row


def require_invocation(row, function, observed):
    from calls import invoked
    row['invoked'] = invoked(function, observed)
    if not row['invoked']:
        row.update(covered=0, total=0, percent=None, passes=False,
                   evidence='no matching Python function invocation recorded')


def summary(rows):
    counts = Counter(row['language'] for row in rows)
    passing = Counter(row['language'] for row in rows if row['passes'])
    missing = Counter(row['language'] for row in rows if not row['total'])
    return {language: dict(functions=total, passing=passing[language],
                           below_80=total - passing[language] - missing[language], unmeasured=missing[language])
            for language, total in sorted(counts.items())}


def run_logged(commands, root, env, path):
    with path.open('w') as log:
        for command in commands:
            subprocess.run(command, cwd=root, env=env, check=True, stdout=log, stderr=subprocess.STDOUT)


def coverage_report(rows, scopes, **fields):
    return dict(scopes=scopes, minimum_percent=MINIMUM_PERCENT,
                passes=bool(rows) and all(row['passes'] for row in rows),
                summary=summary(rows), functions=rows, **fields)


def publish(path, report, *, show_summary=True):
    path.write_text(json.dumps(report, indent=2) + '\n')
    if show_summary:
        print(json.dumps(report['summary'], indent=2))


def generate(args):
    manifest = json.loads(args.manifest.read_text())
    validate_snapshot(ROOT, manifest)
    data = native_lines(args, ROOT)
    from platform_scope import attest_native
    attest_native(ROOT, args.native_sources, data, args.rust_platform)
    if args.shell:
        from shell import merge
        merge(ROOT, args.shell, manifest, data)
    kotlin = read_kotlin(args.jacoco, ROOT / args.kotlin_source, ROOT) if args.jacoco else ([], {})
    from calls import read_calls
    observed = read_calls(args.python_calls) if args.python_calls else set()
    rows = collect(manifest, data, kotlin, args.scope, observed)
    from platform_scope import apply
    rows, excluded = apply(ROOT, manifest, rows, args.rust_platform)
    scopes = args.scope or ['Rust applications, Android app, C EVDI helper and essential installation/packaging scripts; benchmarks excluded']
    report = coverage_report(rows, scopes, rust_platforms=args.rust_platform or ['all'],
                             excluded_platform_functions=excluded)
    publish(args.output, report)
    print('PASS' if report['passes'] else 'FAIL: below-threshold or unmeasured functions remain')
    return 0 if args.report_only else int(not report['passes'])


def arguments():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest='command', required=True)
    capture = sub.add_parser('snapshot')
    capture.add_argument('output', type=Path)
    report = sub.add_parser('check')
    report.add_argument('--manifest', type=Path, required=True)
    report.add_argument('--output', type=Path, required=True)
    for option in ['lcov', 'gcov', 'python-json']:
        report.add_argument('--'+option, type=Path, action='append', default=[])
    report.add_argument('--jacoco', type=Path)
    report.add_argument('--python-calls', type=Path)
    report.add_argument('--shell', type=Path)
    report.add_argument('--kotlin-source', type=Path, default=Path('android/app/src/main/java'))
    report.add_argument('--prefix', type=Path, help='source root used inside a build container')
    report.add_argument('--scope', action='append', default=[], help='explicit source prefix; recorded in report')
    report.add_argument('--rust-platform', choices=['linux', 'windows'], action='append', default=[],
                        help='explicit supported Rust target scope; excluded functions remain in report')
    report.add_argument('--native-sources', type=Path, action='append', default=[],
                        help='verify source hashes accompanying each imported native collection')
    report.add_argument('--report-only', action='store_true', help='write gaps without claiming the gate passed')
    return parser.parse_args()


def main():
    args = arguments()
    if args.command == 'snapshot':
        args.output.write_text(json.dumps(snapshot(ROOT), indent=2) + '\n')
        return 0
    return generate(args)


if __name__ == '__main__':
    raise SystemExit(main())
