#!/usr/bin/env python3
"""T497: run the normal C regressions and enforce every capture function at 80%."""
import argparse
import json
import os
from pathlib import Path
import shlex
import shutil
import sys

from compiler import export_reports
from inventory import owned_functions
from model import result
from readers import gcov_json
from report import coverage_report, publish, run_logged, source_snapshot, sources, validate_inventory

ROOT = Path(__file__).resolve().parents[2]


def scope_paths(root, scope):
    return [path for path in sources(root) if path.as_posix().startswith(scope)]


def prepare(directory, scope='host/evdi/'):
    # Never merge previous executions or overwrite another measurement directory.
    directory.mkdir(parents=True)
    functions = [function for function in owned_functions(ROOT) if function.file.startswith(scope)]
    manifest = source_snapshot(ROOT, scope_paths(ROOT, scope), functions, scope=scope)
    (directory/'manifest.json').write_text(json.dumps(manifest, indent=2) + '\n')
    return functions, manifest


def environment(directory):
    compiler = shutil.which('cc')
    if compiler is None:
        raise ValueError('C coverage requires GCC cc and gcov')
    wrappers = directory/'tools'
    wrappers.mkdir()
    wrapper = wrappers/'cc'
    command = [sys.executable, str(Path(__file__).with_name('compiler.py'))]
    wrapper.write_text('#!/bin/sh\nexec ' + shlex.join(command) + ' "$@"\n')
    wrapper.chmod(0o700)
    variables = dict(os.environ, BLENT_C_COVERAGE=str(directory/'native'), BLENT_REAL_CC=compiler,
                     PATH=str(wrappers) + os.pathsep + os.environ.get('PATH', ''))
    for redirect in ('GCOV_PREFIX', 'GCOV_PREFIX_STRIP'):
        variables.pop(redirect, None)
    return variables


def suite(scope):
    if scope == 'host/accessory/':
        directory = ROOT/'scripts/tests'
        tests = sorted(directory.glob('test_aoa*.py')) + sorted(directory.glob('test_accessory*.py'))
        return [sys.executable, '-m', 'unittest', *(str(path.relative_to(ROOT)) for path in tests)]
    command = ['cargo', 'test', '--locked', '-p', 'blent']
    for target in ['evdi_helper', 'conversion', 'evdi_modules', 'frame_retirement']:
        command.extend(['--test', target])
    return command


def run(directory, scope='host/evdi/'):
    directory = directory.resolve()
    functions, manifest = prepare(directory, scope)
    run_logged([suite(scope)], ROOT, environment(directory), directory/'tests.log')
    validate_inventory(ROOT, manifest, scope_paths(ROOT, scope))
    data = {}
    for path in export_reports(directory/'native'):
        gcov_json(path, ROOT, data)
    rows = [result(function, data) for function in functions]
    report = coverage_report(rows, [scope])
    publish(directory/'report.json', report)
    return int(not report['passes'])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('output', type=Path, help='new directory for raw counters, log and report')
    parser.add_argument('--scope', choices=['host/evdi/', 'host/accessory/'], default='host/evdi/')
    args = parser.parse_args()
    return run(args.output, args.scope)


if __name__ == '__main__':
    raise SystemExit(main())
