#!/usr/bin/env python3
"""T652: repeatable, bounded native Rust mutation campaigns in private copies."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from evidence import collect
import generated
import isolation
from native_supervision import supervise
from workspace import checkout_matches, snapshot, unchanged, write_json

ROOT = Path(__file__).resolve().parents[2]
VERSION = 'cargo-mutants 27.1.0'


def profile(name, platform):
    profiles = json.loads(Path(__file__).with_name('profiles.json').read_text())
    selected = profiles[name]
    if platform not in selected['platforms']:
        raise ValueError(f'{name} requires native {selected["platforms"]}; got {platform}')
    return selected


def command(selected):
    result = ['cargo', 'mutants', '--no-config', '--list', '--json', '--diff', '--colors=never']
    for package in selected['packages']:
        result.extend(['--package', package])
    for path in selected['files']:
        result.extend(['--file', path])
    return result


def environment(output, build_jobs):
    value = dict(os.environ)
    for key in ['CARGO_TARGET_DIR', 'CARGO_BUILD_TARGET', 'CARGO_MUTANTS_OUTPUT']:
        value.pop(key, None)
    scratch = output / 'scratch'
    scratch.mkdir()
    value.update(TMPDIR=str(scratch), TMP=str(scratch), TEMP=str(scratch),
                 CARGO_BUILD_JOBS=str(build_jobs), CARGO_TERM_COLOR='never', CARGO_NET_OFFLINE='true')
    return value


def discover(source, output, env, selected, interval):
    log = output / 'discovery.log'
    with (output / 'inventory.json').open('wb') as inventory:
        process = supervise(command(selected), source, env, log, interval, stdout=inventory)
    if process.get('code') != 0 or process['status'] != 'completed':
        raise ValueError(f'Candidate discovery failed: {process}')
    return json.loads((output / 'inventory.json').read_text())


def run(args):
    selected = profile(args.profile, sys.platform)
    output = args.output.resolve()
    if output.is_relative_to(ROOT.resolve()):
        raise ValueError('Output must be outside the source checkout')
    output.mkdir(parents=True)
    version = subprocess.check_output(['cargo', 'mutants', '--version'], text=True).strip()
    if version != VERSION:
        raise ValueError(f'Requires {VERSION}; got {version}')
    source = output / 'source'
    hashes = snapshot(ROOT, source)
    env = environment(output, args.build_jobs)
    argv = generated.commands(selected)
    env = isolation.prepare(output, {'build': argv['Build'], 'test': argv['Test']}, env)
    env['CARGO_TARGET_DIR'] = str(output / 'baseline-target')
    manifest = dict(source_commit=subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=ROOT,
                    text=True).strip(), sources=hashes, profile=args.profile, selection=selected,
                    platform=sys.platform, version=version, discovery=command(selected), phases=argv,
                    jobs=args.jobs, build_jobs=args.build_jobs)
    write_json(output / 'manifest.json', manifest)
    try:
        inventory = discover(source, output, env, selected, args.checkpoint_interval)
        baseline, rows, intact = generated.execute(output, source, hashes, inventory, env, argv, args)
        report = collect(inventory, baseline, rows, intact and unchanged(source, hashes))
    except (OSError, ValueError, KeyError, TypeError) as error:
        report = dict(passes=False, complete=False, error=str(error), outcomes={'tool_error': 1},
                      whole_project_mutation_score=None)
    report.update(profile=args.profile, platform=sys.platform, checkout_matches_snapshot=checkout_matches(ROOT, hashes))
    write_json(output / 'report.json', report)
    print(json.dumps(report, indent=2))
    return int(not report['passes'])


def positive(text):
    value = int(text)
    if value <= 0:
        raise argparse.ArgumentTypeError('Must be positive')
    return value


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--profile', required=True)
    parser.add_argument('--output', required=True, type=Path)
    parser.add_argument('--jobs', type=positive, default=2)
    parser.add_argument('--build-jobs', type=positive, default=6)
    parser.add_argument('--checkpoint-interval', type=positive, default=30)
    return run(parser.parse_args())


if __name__ == '__main__':
    raise SystemExit(main())
