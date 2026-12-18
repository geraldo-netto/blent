"""Run discovered Rust mutants with identical, independently supervised Cargo phases."""
from concurrent.futures import ThreadPoolExecutor, as_completed
import re
import shutil
import threading

import isolation
from evidence import identity
from generated_edits import edit
from native_supervision import cancellation, supervise
from workspace import private_unchanged, write_json


def commands(selected):
    packages = selected.get('test_packages', selected['packages'])
    cargo = ['cargo', 'test', '--locked', '--offline', '--no-fail-fast',
             *('--package=' + p for p in packages), *selected['cargo_args']]
    return {'Build': [*cargo, '--no-run'], 'Test': [*cargo, *selected.get('test_args', [])]}


def classify(phase, result, log):
    if result['status'] != 'completed':
        return result['status']
    if phase == 'Build':
        return build_result(result['code'], log)
    return test_result(result['code'], log)


DIAGNOSTIC = re.compile(r'^error(?:\[E\d+\])?:')
LOCATION = re.compile(r'^\s*--> \S.*:\d+:\d+$')
TOOL_FAILURE = re.compile(r'^error: (?:linking with |linker |could not exec the linker)')


def build_result(code, log):
    if code == 0:
        return 'built'
    with log.open(errors='replace') as stream:
        located, compilation, tool = build_evidence(stream)
    # T1927: only a located compiler diagnostic is attributable to the edit;
    # linker or tool failures, alone or mixed in, leave the candidate incomplete.
    return 'unviable' if located and compilation and not tool else 'tool_error'


def build_evidence(lines):
    located = compilation = tool = diagnostic = False
    for line in lines:
        if 'could not compile' in line:
            compilation, diagnostic = True, False
        elif DIAGNOSTIC.match(line):
            tool |= bool(TOOL_FAILURE.match(line))
            diagnostic = not TOOL_FAILURE.match(line)
        else:
            located |= diagnostic and bool(LOCATION.match(line.rstrip('\n')))
    return located, compilation, tool


def test_result(code, log):
    passed = failed = 0
    with log.open(errors='replace') as stream:
        for line in stream:
            counts = re.match(r'^test result: (?:ok|FAILED)\. (\d+) passed; (\d+) failed', line)
            if counts:
                passed += int(counts[1])
                failed += int(counts[2])
    if code == 101 and failed:
        return 'caught'
    if code == 0 and not failed and passed:
        return 'survived'
    return 'tool_error'


def phases(source, logs, env, argv, interval, cancel):
    logs.mkdir()
    observations = {}
    for phase, command in argv.items():
        log = logs / (phase.lower() + '.log')
        native = isolation.command(command, logs.parent)
        try:
            result = supervise(native, source, env, log, interval, cancel=cancel)
        except KeyboardInterrupt:
            cancel.set()
            result = dict(status='cancelled', command=native)
        observations[phase] = result
        outcome = classify(phase, result, log)
        if outcome != 'built':
            break
    return dict(outcome=outcome, phases=observations)


def run_one(source, hashes, case, row, env, argv, interval, cancel):
    path, original, changed = edit(source, hashes, row)
    try:
        path.write_bytes(changed)
        result = phases(source, case, env, argv, interval, cancel)
        return dict(identity=identity(row), name=row['name'], **result)
    finally:
        path.write_bytes(original)


def lane(output, source, hashes, cases, env, argv, interval, cancel, publish):
    work = output / ('lane-' + str(cases[0][0]))
    shutil.copytree(source, work)
    private_env = dict(env, CARGO_TARGET_DIR=str(work.parent / (work.name + '-target')))
    for index, row in cases:
        if cancel.is_set():
            break
        case = output / ('case-%06d' % index)
        result = run_one(work, hashes, case, row, private_env, argv, interval, cancel)
        if not private_unchanged(work, hashes):
            cancel.set()
            publish(index, dict(result, outcome='tool_error', error='Candidate changed source snapshot'))
            return False
        publish(index, result)
        if result['outcome'] not in ('caught', 'survived', 'unviable'):
            cancel.set()
    return True


def execute(output, source, hashes, inventory, env, argv, args):
    if not inventory or len({identity(row) for row in inventory}) != len(inventory):
        raise ValueError('Generated inventory must be nonempty and unique')
    for row in inventory:
        edit(source, hashes, row)
    cancel = threading.Event()
    baseline = phases(source, output / 'baseline', env, argv, args.checkpoint_interval, cancel)
    baseline['outcome'] = {'survived': 'passed', 'caught': 'failed'}.get(baseline['outcome'], baseline['outcome'])
    rows = {}
    lock = threading.Lock()

    def publish(index, result):
        with lock:
            rows[index] = result
            write_json(output / 'partial.json', [rows[i] for i in sorted(rows)])
            print(f'Completed {len(rows)}/{len(inventory)} candidates: {result["outcome"]} {result["name"]}', flush=True)

    intact = private_unchanged(source, hashes)
    if intact and baseline['outcome'] == 'passed':
        intact = run_lanes(output, source, hashes, inventory, env, argv, args, cancel, publish)
    return baseline, [rows[i] for i in sorted(rows)], intact


def run_lanes(output, source, hashes, inventory, env, argv, args, cancel, publish):
    jobs = min(args.jobs, len(inventory))
    indexed = list(enumerate(inventory))
    with cancellation(), ThreadPoolExecutor(max_workers=jobs) as pool:
        workers = []
        try:
            for i in range(jobs):
                workers.append(pool.submit(lane, output, source, hashes, indexed[i::jobs], env,
                                           argv, args.checkpoint_interval, cancel, publish))
            results = [worker.result() for worker in as_completed(workers)]
        except KeyboardInterrupt:
            cancel.set()
            results = [worker.result() for worker in workers]
        except BaseException:
            cancel.set()
            raise
    return all(results)
