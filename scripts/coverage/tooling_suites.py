#!/usr/bin/env python3
"""T2842: run the scripts/tests suites that host/tests/tooling.rs does not run whole.

tooling.rs owns the Python modules it invokes as complete files, through a
`discover -p` pattern or a named loop. Script coverage already runs that Rust
suite, so discovering those modules again repeats the same configuration.
Partial (`-k`) invocations stay in discovery. Standalone and developer
`unittest discover` entry points are unchanged.
"""
from fnmatch import fnmatch
from pathlib import Path
import re
import sys
import unittest

DIRECT = re.compile(r'"scripts/tests/(test_\w+\.py)"')
PATTERN = re.compile(r'\.arg\(repo\(\)\.join\("scripts/tests"\)\)\s*\.args\(\["-p", "([^"]+)"\]\)')
LOOP = re.compile(r'for name in \[([^\]]*)\]')


def commands(tooling):
    """Yield (preceding text, command text) for each python3 invocation."""
    pieces = tooling.split('Command::new("python3")')
    for before, chunk in zip(pieces, pieces[1:]):
        yield before, re.split(r'\.(?:output|status)\(\)', chunk, maxsplit=1)[0]


def owned_in(before, command, available):
    if '"-k"' in command:
        return set()
    names = set(DIRECT.findall(command))
    for pattern in PATTERN.findall(command):
        names.update(name for name in available if fnmatch(name, pattern))
    if '.join("scripts/tests").join(name)' in command:
        loops = LOOP.findall(before)
        names.update(re.findall(r'"(test_\w+\.py)"', loops[-1] if loops else ''))
    return names


def owned_modules(tooling, available):
    owned = set()
    for before, command in commands(tooling):
        owned |= owned_in(before, command, available)
    return owned


def require_entry_points(tooling, tests):
    """A module run as a file executes nothing without unittest.main()."""
    for before, command in commands(tooling):
        if '"discover"' in command:
            continue
        for name in owned_in(before, command, []):
            if 'unittest.main(' not in (tests/name).read_text():
                raise ValueError(f'{name} is run whole by tooling.rs but lacks unittest.main()')


def repository_owned(root):
    tests = root/'scripts/tests'
    tooling = (root/'host/tests/tooling.rs').read_text()
    require_entry_points(tooling, tests)
    return owned_modules(tooling, sorted(path.name for path in tests.glob('test_*.py')))


def without(suite, modules):
    kept = unittest.TestSuite()
    for test in suite:
        if isinstance(test, unittest.TestSuite):
            kept.addTest(without(test, modules))
        elif type(test).__module__ + '.py' not in modules:
            kept.addTest(test)
    return kept


def main(root):
    tests = root/'scripts/tests'
    owned = repository_owned(root)
    sys.path.insert(0, str(tests))
    suite = unittest.defaultTestLoader.discover(str(tests), pattern='test_*.py', top_level_dir=str(tests))
    result = unittest.TextTestRunner().run(without(suite, owned))
    return 0 if result.wasSuccessful() else 1


if __name__ == '__main__':
    raise SystemExit(main(Path(sys.argv[1]).resolve()))
