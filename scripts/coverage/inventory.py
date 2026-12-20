"""Owned source functions; test-only code is excluded by location or Rust cfg."""
import ast
from itertools import groupby
from pathlib import Path
import re
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'complexity'))
from check import source_files, language
from syntax import parse, walk, function_name, embedded_python
from rust_source import path_records, records as rust_records
from model import Function
import java_source
import java_constructors


def fixture(path):
    return bool({'test', 'tests', 'testdata', 'test_support'} & set(path.parts)
                or re.search(r'(^test_|^tests?\.|_tests?\.|_test_support\.)', path.name))


def essential_script(path):
    if path.parts[0] == 'packaging':
        return language(path) in {'python', 'shell'}
    return str(path) in {
        'scripts/build-release.sh', 'scripts/archive-linux-bundle.sh', 'scripts/release-lock.sh',
        'scripts/copy-distribution-docs.sh',
        'scripts/user-registration.sh', 'scripts/install.sh', 'scripts/setup-system.sh', 'scripts/config-file.sh', 'scripts/gpu-boot-order.sh', 'scripts/setup-evdi.sh', 'scripts/provision-webcams.sh', 'scripts/provision-display.sh', 'scripts/stage-linux-bundle.sh',
        'scripts/verify-release-apk.py', 'scripts/write-desktop-entry.sh', 'scripts/write-systemd-service.sh',
        'scripts/ci/build-artifacts.sh', 'scripts/ci/build-arch-package.sh',
        'scripts/ci/verify-portability.py',
    }


def coverage_source(path):
    if essential_script(path):
        return True
    if {'benchmarks', 'benches', 'examples', 'docs', 'scripts'} & set(path.parts):
        return False
    if path.suffix == '.rs':
        return True
    if path.suffix in {'.c', '.h'}:
        return path.as_posix().startswith(('host/evdi/', 'host/accessory/'))
    return path.suffix in {'.java', '.kt'} and path.as_posix().startswith('android/app/src/')


def module_path(root, path, record):
    if record.detail['path'] is not None:
        return (root / path.parent / record.detail['path']).resolve()
    if record.detail['inline']:
        return None
    base = path.parent if path.stem in {'lib', 'main', 'mod', 'linux_main', 'windows_main'} else path.with_suffix('')
    name = record.name
    for relative in [base / (name + '.rs'), base / name / 'mod.rs']:
        if (root / relative).is_file():
            return (root / relative).resolve()
    return None


def rust_test_files(root, paths):
    references = {}
    for path, records in path_records(root, paths):
        for record in records:
            if record.kind != 'module':
                continue
            destination = module_path(root, path, record)
            if destination is not None:
                references.setdefault(destination, []).append(((root / path).resolve(), record.test_only))
    return test_dependencies(root, paths, references)


def test_dependencies(root, paths, references):
    excluded = {(root / path).resolve() for path in paths if fixture(path)}
    while True:
        found = {path for path, owners in references.items()
                 if all(test or source in excluded for source, test in owners)}
        if found <= excluded:
            return excluded
        excluded.update(found)


def syntax_functions(path, source, kind):
    if kind == 'rust':
        yield from rust_functions(path, source)
        return
    nodes = [node for node in walk(parse(source, kind)) if node.type == 'function_definition']
    for node in nodes:
        nested = tuple((child.start_point.row + 1, child.end_point.row + 1)
                       for child in nodes if child != node
                       and node.start_byte < child.start_byte < node.end_byte)
        yield Function(str(path), function_name(node), node.start_point.row + 1,
                       node.end_point.row + 1, kind, nested)


def rust_functions(path, source):
    yield from rust_function_rows(path, rust_records(source))


def rust_function_rows(path, records):
    functions = [row for row in records if row.kind == 'function']
    for row in functions:
        if row.test_only:
            continue
        nested = tuple((child.first, child.last) for child in functions
                       if row.start < child.start < row.end)
        yield Function(str(path), row.name, row.first, row.last, 'rust', nested)


def python_functions(path, source):
    kinds = (ast.FunctionDef, ast.AsyncFunctionDef)
    nodes = [node for node in ast.walk(ast.parse(source)) if isinstance(node, kinds)]
    for node in nodes:
        nested = tuple((child.lineno, child.end_lineno) for child in nodes
                       if node.lineno < child.lineno <= node.end_lineno)
        entry = min([node.lineno] + [item.lineno for item in node.decorator_list])
        yield Function(str(path), node.name, node.lineno, node.end_lineno, 'python', nested,
                       entry=entry, body=node.body[0].lineno)


def java_functions(path, source):
    for node in java_source.declarations(source):
        first = node.start_point.row + 1
        constructor = java_constructors.identity(node) if node.type == 'constructor_declaration' else None
        yield Function(str(path), java_source.name(node), first, node.end_point.row + 1, 'java',
                       entry=first, constructor=constructor)


def file_functions(path, source, kind):
    if kind == 'python':
        yield from python_functions(path, source)
    elif kind == 'java':
        yield from java_functions(path, source)
    elif kind in {'rust', 'c', 'shell'}:
        yield from syntax_functions(path, source, kind)
    if kind == 'shell':
        for offset, body in embedded_python(source):
            yield from python_functions(path, '\n' * offset + body)



def owned_functions(root):
    # Apply the established coverage scope before parsing: archived benchmark
    # fragments are not compilation units and cannot certify maintained code.
    all_paths = [path for path in source_files(root) if coverage_source(path)]
    paths = [path for path in all_paths if not fixture(path)]
    test_files = rust_test_files(root, [path for path in all_paths if path.suffix == '.rs'])
    available = (path for path in paths if (root / path).resolve() not in test_files)
    for kind, group in groupby(available, key=language):
        if kind == 'rust':
            for path, records in path_records(root, group):
                yield from rust_function_rows(path, records)
        else:
            for path in group:
                yield from file_functions(path, (root / path).read_text(), kind)
