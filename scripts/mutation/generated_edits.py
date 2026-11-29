"""Validate pinned cargo-mutants discovery against the exact private source bytes."""
import hashlib
import re

MARKER = ' /* ~ changed by cargo-mutants ~ */'
HEADER = re.compile(r'^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@.*$')


def offset(lines, position):
    index = position['line'] - 1
    column = position['column'] - 1
    if not 0 <= index < len(lines) or not 0 <= column <= len(lines[index].rstrip('\r\n')):
        raise ValueError('Mutation position outside source')
    return sum(map(len, lines[:index])) + column


def hunk_lines(body):
    left, right = [], []
    for line in body:
        if line == r'\ No newline at end of file':
            continue
        if not line or line[0] not in ' +-':
            raise ValueError('Invalid generated patch line')
        if line[0] != '+':
            left.append(line[1:])
        if line[0] != '-':
            right.append(line[1:])
    return left, right


def hunks(diff, file):
    lines = diff.splitlines()
    if len(lines) < 3 or lines[0] != '--- ' + file or not lines[1].startswith('+++ '):
        raise ValueError('Invalid generated patch header')
    starts = [i for i in range(2, len(lines)) if HEADER.fullmatch(lines[i])]
    if not starts or starts[0] != 2:
        raise ValueError('Missing generated hunk')
    for start, end in zip(starts, starts[1:] + [len(lines)]):
        yield HEADER.fullmatch(lines[start]).groups(), hunk_lines(lines[start + 1:end])


def check_side(source, position, count, body, previous):
    count = int(count or 1)
    index = int(position) - int(count > 0)
    if index < previous or index + count > len(source) or count != len(body):
        raise ValueError('Invalid generated hunk range')
    if source[index:index + count] != body:
        raise ValueError('Candidate differs from generated hunk')
    return source[previous:index], index + count


def verify_diff(diff, file, before, after):
    old, new = before.splitlines(), after.splitlines()
    last_old = last_new = 0
    for (a, a_count, b, b_count), (left, right) in hunks(diff, file):
        untouched_old, last_old = check_side(old, a, a_count, left, last_old)
        untouched_new, last_new = check_side(new, b, b_count, right, last_new)
        if untouched_old != untouched_new:
            raise ValueError('Unexpected edit outside generated hunk')
    if old[last_old:] != new[last_new:]:
        raise ValueError('Unexpected trailing edit')


def edit(source, hashes, row):
    name = row['file']
    path = source / name
    if name not in hashes or path.resolve() != path.absolute() or not path.is_relative_to(source):
        raise ValueError('Candidate must name an original owned source file')
    original = path.read_bytes()
    if hashlib.sha256(original).hexdigest() != hashes[name]:
        raise ValueError('Changed candidate input')
    text = original.decode('utf-8')
    lines = text.splitlines(keepends=True)
    start = offset(lines, row['span']['start'])
    end = offset(lines, row['span']['end'])
    if end < start:
        raise ValueError('Reversed candidate span')
    replaced = text[:start] + row['replacement'] + MARKER + text[end:]
    verify_diff(row['diff'], name, text, replaced)
    return path, original, replaced.encode('utf-8')
