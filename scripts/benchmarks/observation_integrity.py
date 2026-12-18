"""Offline evidence requirements; historical files are read without modification."""
import gzip
import json
import re
import zlib


LOG_CHUNK_CHARS = 64 * 1024
LOG_LINE_ENDS = '\n\r\v\f\x1c\x1d\x1e\x85\u2028\u2029'
LOG_TIMESTAMP = re.compile(r'^\s*\d+\.\d+\s')
LOG_TIMESTAMP_PREFIX = re.compile(r'\s*(?:(\d+)(?:\.(\d*))?)?')


def covered(rows, start, end, gap):
    times = sorted(row['utc'] for row in rows if start <= row.get('utc', -1) < end)
    if len(times) < 2:
        return False
    points = [start, *times, end]
    return all(b - a <= gap for a, b in zip(points, points[1:]))


def identity_problem(rows, expected_pid):
    if not rows:
        return 'Android process evidence missing'
    identities = {(row.get('pid'), row.get('start_ticks')) for row in rows}
    if len(identities) != 1 or any(None in identity for identity in identities):
        return 'Android process changed or identity evidence missing'
    if expected_pid is not None and next(iter(identities))[0] != expected_pid:
        return 'Android process differs from logged PID'
    return None


def pending_timestamp_prefix(fragment):
    """Keep only which part of the numeric prefix can continue in the next chunk."""
    match = LOG_TIMESTAMP_PREFIX.fullmatch(fragment)
    if match is None:
        return None
    seconds, fraction = match.groups()
    if fraction is not None:
        return '0.0' if fraction else '0.'
    return '0' if seconds else ''


def log_has_timestamp(source):
    prefix = ''
    found = False
    while chunk := source.read(LOG_CHUNK_CHARS):
        # Continue reading after a receipt to validate the entire compressed stream.
        if found:
            continue
        for line in chunk.splitlines(keepends=True):
            if prefix is not None:
                fragment = prefix + line.rstrip(LOG_LINE_ENDS)
                if fragment.isspace():
                    prefix = ''
                elif LOG_TIMESTAMP.match(fragment):
                    found = True
                    break
                else:
                    prefix = pending_timestamp_prefix(fragment)
            if line[-1] in LOG_LINE_ENDS:
                prefix = ''
    return found


def android_log_has_timestamp(folder):
    path = folder / 'android.log'
    with path.open() if path.exists() else gzip.open(str(path) + '.gz', 'rt') as source:
        return log_has_timestamp(source)


def phase_evidence(phases, samples, logs):
    reasons = []
    for start, end in zip(phases, phases[1:]):
        if not start.get('measured'):
            continue
        begin, finish = start['utc'], end['utc']
        if not covered(samples, begin, finish, 30):
            reasons.append('missing or stale samples in measured phase')
        if not any(begin <= row.get('utc', -1) < finish for row in logs):
            reasons.append('missing host logs in measured phase')
    return reasons


def phase_health(phases, health, receipts):
    reasons = []
    for start, end in zip(phases, phases[1:]):
        if not start.get('measured'):
            continue
        if not covered(health, start['utc'], end['utc'], 4):
            reasons.append('tablet session observations missing or stale')
        if not any(start['utc'] <= stamp < end['utc'] for stamp in receipts):
            reasons.append('missing Android log receipts in measured phase')
    return reasons


def guarded_evidence(folder, meta, phases, load_lines):
    report = json.loads((folder / 'observer.json').read_text())
    reasons = list(report.get('errors', []))
    if report.get('complete') is not True:
        reasons.append('observers did not finish cleanly')
    health = load_lines(folder, 'android-session.jsonl')
    problem = identity_problem(health, meta.get('android_pid'))
    if problem:
        reasons.append(problem)
    if any(row.get('foreground') is not True for row in health):
        reasons.append('tablet foreground verification failed')
    reasons.extend(phase_health(phases, health, report.get('log_receipts', {}).get('android.log', [])))
    return reasons


def observation_integrity(folder, meta, phases, samples, logs, load_lines):
    reasons = []
    problem = identity_problem([row.get('android', {}) for row in samples], meta.get('android_pid'))
    if problem:
        reasons.append(problem)
    try:
        if not android_log_has_timestamp(folder):
            reasons.append('missing Android logs')
        reasons.extend(phase_evidence(phases, samples, logs))
        if meta.get('observation_guard_version') == 1:
            reasons.extend(guarded_evidence(folder, meta, phases, load_lines))
    except (OSError, EOFError, zlib.error, ValueError, KeyError, TypeError) as error:
        reasons.append(f'missing or invalid observation evidence: {error}')
    return reasons
