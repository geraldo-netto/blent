"""Compare generated candidate identities, phase commands and complete outcomes."""
from collections import Counter
import json


def identity(mutant):
    return json.dumps([mutant['file'], mutant['span'], mutant['replacement']], sort_keys=True)


def phase_commands(row):
    return {phase: part.get('command') for phase, part in row.get('phases', {}).items()}


def verified_commands(row, expected):
    actual = phase_commands(row)
    phases = {'Build', 'Test'} if row['outcome'] in {'caught', 'survived'} else set(actual)
    return bool(actual) and set(actual) == phases and all(
        bool(argv) and argv == expected.get(phase) for phase, argv in actual.items())


def collect(inventory, baseline, rows, intact):
    expected = [identity(row) for row in inventory]
    actual = [row['identity'] for row in rows]
    counts = Counter(row['outcome'] for row in rows)
    commands = phase_commands(baseline)
    matches = set(commands) == {'Build', 'Test'} and all(verified_commands(row, commands) for row in rows)
    unique = bool(expected) and len(set(expected)) == len(expected)
    complete = unique and expected == actual and baseline.get('outcome') == 'passed' and intact
    complete = complete and matches and set(counts) <= {'caught', 'survived', 'unviable'}
    return dict(complete=complete, passes=complete and counts['caught'] == len(expected),
                baseline=baseline, baseline_matches_mutants=matches, candidates=len(expected),
                outcomes=dict(counts), cases=rows, snapshot_unchanged=intact, whole_project_mutation_score=None)
