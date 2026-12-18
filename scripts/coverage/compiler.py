#!/usr/bin/env python3
"""T497: preserve GCC counters from temporary normal-suite C executables."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile


def c_sources(arguments):
    return [Path(arg).resolve() for arg in arguments if arg.endswith('.c') and Path(arg).is_file()]


def compilation(arguments):
    sources = c_sources(arguments)
    if not sources or '-o' not in arguments:
        return None
    index = arguments.index('-o') + 1
    if index >= len(arguments):
        return None
    return Path(arguments[index]).absolute(), sources


def capture_notes(destination, sources):
    notes = sorted(destination.glob('*.gcno'))
    if len(notes) != len(sources):
        raise ValueError(f'compiler produced {len(notes)} coverage notes for {len(sources)} C inputs')
    return [note.name for note in notes]


def owned_compilation(sources, root):
    directories = [root / name for name in ['host/evdi', 'host/accessory', 'host/tests', 'scripts/benchmarks']]
    return any(source.is_relative_to(directory) for source in sources for directory in directories)


def compile_with_profile(compiler, arguments, report, root=None):
    invocation = compilation(arguments)
    if invocation is None:
        return subprocess.run([compiler, *arguments], check=False).returncode
    output, sources = invocation
    if root is not None and not owned_compilation(sources, root):
        return subprocess.run([compiler, *arguments], check=False).returncode
    report.mkdir(parents=True, exist_ok=True)
    destination = Path(tempfile.mkdtemp(prefix='c-', dir=report.resolve()))
    command = [compiler, *arguments, '--coverage', '-fprofile-update=atomic', '-dumpdir', str(destination) + os.sep]
    result = subprocess.run(command, check=False)
    if result.returncode:
        return result.returncode
    notes = capture_notes(destination, sources)
    (destination / 'compile.json').write_text(json.dumps(dict(command=command, output=str(output), notes=notes)) + '\n')
    return 0


def invocation_notes(directory, manifest):
    expected = json.loads(manifest.read_text())['notes']
    notes = sorted(directory.glob('*.gcno'))
    if not notes or [note.name for note in notes] != expected:
        raise ValueError(f'coverage notes differ from original compiler invocation: {directory}')
    counters = {note.with_suffix('.gcda') for note in notes}
    unexpected = set(directory.rglob('*.gcda')) - counters
    if unexpected:
        raise ValueError(f'unexpected or ambiguous coverage counter: {min(unexpected)}')
    return notes


def export_reports(report):
    outputs = []
    for manifest in sorted(report.resolve().glob('c-*/compile.json')):
        directory = manifest.parent
        notes = invocation_notes(directory, manifest)
        subprocess.run(['gcov', '--json-format', *map(str, notes)], cwd=directory, check=True,
                       stdout=subprocess.DEVNULL)
        outputs.extend(note.with_suffix('.gcov.json.gz') for note in notes)
    return sorted(outputs)


def main():
    report = Path(os.environ['BLENT_C_COVERAGE']).resolve()
    compiler = os.environ['BLENT_REAL_CC']
    if Path(compiler).resolve() == Path(sys.argv[0]).resolve():
        raise ValueError('coverage compiler cannot recursively invoke itself')
    return compile_with_profile(compiler, sys.argv[1:], report, Path(__file__).resolve().parents[2])


if __name__ == '__main__':
    raise SystemExit(main())
