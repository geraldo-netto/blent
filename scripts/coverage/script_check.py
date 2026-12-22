#!/usr/bin/env python3
"""Collect Python and Bash from the normal isolated tooling regressions (T497)."""
import argparse
import configparser
import json
import os
from pathlib import Path
import subprocess
import shutil
import sys

import coverage
from calls import read_calls
from inventory import essential_script, owned_functions
from readers import python_json
from report import collect, coverage_report, publish, run_logged, sources, source_snapshot, validate_inventory
from shell import merge

ROOT = Path(__file__).resolve().parents[2]


def script_sources(root):
    return [path for path in sources(root) if essential_script(path)
            or path.as_posix() == 'host/tests/tooling.rs']


def snapshot(root):
    functions = (f for f in owned_functions(root) if essential_script(Path(f.file)))
    return source_snapshot(root, script_sources(root), functions, scope='Python and shell')


def validate_snapshot(root, manifest):
    validate_inventory(root, manifest, script_sources(root))


def configuration(directory, root):
    config = configparser.ConfigParser(interpolation=None)
    config['run'] = dict(core='ctrace', parallel='true', plugins='copies',
                         source=str(root), data_file=str(directory/'.coverage'))
    path = directory/'coverage.ini'
    with path.open('w') as stream:
        config.write(stream)
    return path


def native_tracers():
    system = shutil.which('python3')
    if system is None:
        raise ValueError('python3 with a native coverage tracer is required')
    interpreters = [sys.executable, system]
    if Path('/usr/bin/python3').is_file():
        interpreters.append('/usr/bin/python3')
    parent = str(Path(coverage.__file__).resolve().parent.parent)
    probe = f'import sys; sys.path.insert(0, {parent!r}); from coverage.tracer import CTracer'
    for executable in dict.fromkeys(interpreters):
        result = subprocess.run([executable, '-I', '-S', '-c', probe], capture_output=True, text=True)
        if result.returncode:
            raise ValueError(f'{executable} cannot load the native coverage tracer; '
                             'create the coverage venv with /usr/bin/python3 and use matching python3 on PATH: '
                             + result.stderr.strip())


def environment(directory, root):
    native_tracers()
    hook = directory/'hook'
    hook.mkdir()
    tools = Path(__file__).resolve().parent
    # Append tool imports; do not replace the tested program's own module search.
    (hook/'sitecustomize.py').write_text(
        f'import sys\nsys.path.append({str(tools)!r})\nfrom startup import start\nstart()\n')
    # Coverage's installed .pth startup can precede sitecustomize; its plugin
    # must already be importable at that point, including in system Python.
    paths = [str(hook), str(tools), str(Path(coverage.__file__).resolve().parent.parent)]
    paths.extend(filter(None, os.environ.get('PYTHONPATH', '').split(os.pathsep)))
    return dict(os.environ, COVERAGE_CORE='ctrace', PYTHONPATH=os.pathsep.join(paths), PYTHONNOUSERSITE='1',
                COVERAGE_PROCESS_START=str(configuration(directory, root)),
                BLENT_COVERAGE_ROOT=str(root), BLENT_COVERAGE_MANIFEST=str(directory/'manifest.json'),
                BLENT_PYTHON_CALLS=str(directory/'calls'),
                BLENT_SHELL_COVERAGE_PYTHON=sys.executable,
                BLENT_SHELL_COVERAGE_ORIGINS=str(tools/'shell_origins.py'),
                BASH_ENV=str(tools/'trace.sh'), BLENT_SHELL_COVERAGE_DIR=str(directory/'shell'))


def commands(root, runtime=None):
    if runtime is not None:
        yield [sys.executable, str(root/'packaging/appimage/runtime/verify.py'), str(runtime.resolve())]
    yield ['cargo', 'test', '--locked', '-p', 'blent', '--test', 'tooling']
    # T2842: the tooling suite already runs some scripts/tests modules whole.
    yield ['python3', str(root/'scripts/coverage/tooling_suites.py'), str(root)]
    for directory in ['scripts/complexity', 'scripts/coverage']:
        yield [sys.executable, '-m', 'unittest', 'discover', '-s', str(root/directory), '-p', 'test_*.py']


def python_report(directory, root, env):
    base = [sys.executable, '-m', 'coverage']
    option = '--rcfile=' + str(directory/'coverage.ini')
    # Reporting is outside the measured subprocesses, using their exact same source manifest.
    clean = {key: value for key, value in env.items()
             if key not in {'COVERAGE_PROCESS_START', 'BLENT_PYTHON_CALLS', 'BASH_ENV'}}
    with (directory/'reporting.log').open('w') as log:
        for args in [['combine', option, '--keep', str(directory)],
                     ['json', option, '-o', str(directory/'python.json')]]:
            subprocess.run([*base, *args], cwd=root, env=clean, check=True, stdout=log, stderr=subprocess.STDOUT)


def finish(directory, manifest, env):
    validate_snapshot(ROOT, manifest)
    python_report(directory, ROOT, env)
    data = {}
    python_json(directory/'python.json', ROOT, data)
    merge(ROOT, directory/'shell', manifest, data)
    relevant = dict(manifest, functions=[f for f in manifest['functions'] if f['language'] in {'python', 'shell'}])
    rows = collect(relevant, data, ([], {}), [], read_calls(directory/'calls'))
    report = coverage_report(rows, ['essential installation, EVDI setup and packaging scripts'])
    publish(directory/'report.json', report)
    return report['passes']


def run(directory, report_only, runtime=None):
    directory = directory.resolve()
    directory.mkdir(parents=True)
    manifest = snapshot(ROOT)
    (directory/'manifest.json').write_text(json.dumps(manifest, indent=2) + '\n')
    env = environment(directory, ROOT)
    run_logged(commands(ROOT, runtime), ROOT, env, directory/'tests.log')
    passed = finish(directory, manifest, env)
    print('PASS' if passed else 'FAIL: script functions remain below threshold or unmeasured')
    return 0 if report_only else int(not passed)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('output', type=Path, help='new evidence directory; existing directories are rejected')
    parser.add_argument('--runtime', type=Path, help='run native verification on this patched AppImage runtime')
    parser.add_argument('--report-only', action='store_true', help='report remaining gaps without claiming success')
    args = parser.parse_args()
    return run(args.output, args.report_only, args.runtime)


if __name__ == '__main__':
    raise SystemExit(main())
