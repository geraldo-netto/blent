"""Run an explicit decoder experiment plan, aborting on interruption or failure."""
import decoder_device as DEVICE
from codec_artifacts import document
import json
from pathlib import Path
import re
import shutil
from types import SimpleNamespace
from android_device import Device


def validate_fields(row):
    profiles = {profile for _, profile in DEVICE.VARIANTS + DEVICE.INPUT_VARIANTS} | {'render-latest'}
    if row['profile'] not in profiles:
        raise ValueError('unknown replay profile')
    burst = row.get('burst', 1)
    if type(burst) is not int or not 1 <= burst <= 32:
        raise ValueError('invalid replay burst')
    for key, low, high in [('rate', 1, 90), ('seconds', 1, 600), ('warmup', 0, 60), ('trial', 0, 1000)]:
        if type(row[key]) is not int or not low <= row[key] <= high:
            raise ValueError(f'invalid replay {key}')


def validate(plan):
    if not isinstance(plan, list) or not plan:
        raise ValueError('empty or invalid replay plan')
    seen = set()
    for row in plan:
        validate_fields(row)
        if not re.fullmatch(r'[a-z][a-z0-9-]*', row['scene']):
            raise ValueError('invalid scene name')
        identity = (row['scene'], row['rate'], row['trial'], row['profile'])
        if identity in seen:
            raise ValueError('duplicate trial identity')
        seen.add(identity)


def verify_apk(serial, provenance):
    package = provenance['package']
    digest = Device(serial).apk_sha256(package)
    if digest != provenance['apk_sha256']:
        raise ValueError('installed replay APK differs from supplied provenance')


def run(args, acquire):
    plan, plan_sha256 = document(args.plan)
    validate(plan)
    provenance = json.loads(args.provenance.read_text())
    package = provenance['package']
    if package not in ('com.blent.decoderbench.baseline', 'com.blent.decoderbench.candidate'):
        raise ValueError('unexpected replay package')
    variant = package.rsplit('.', 1)[1]
    with acquire(package):
        execute(args, plan, plan_sha256, provenance, variant)


def execute(args, plan, plan_sha256, provenance, variant):
    args.output.mkdir()
    metadata = dict(plan=plan, plan_sha256=plan_sha256,
                    provenance=provenance, serial=args.serial,
                    fingerprint=Device(args.serial).fingerprint())
    verify_apk(args.serial, provenance)
    (args.output / 'metadata.json').write_text(json.dumps(metadata, indent=2) + '\n')
    for name in ('decoder-plan.py', 'decoder_plan.py', 'decoder-device.py', 'decoder_device.py'):
        shutil.copy2(Path(__file__).with_name(name), args.output / (name + '.txt'))
    for item in plan:
        fixture = (args.plan.parent / item['fixture']).resolve()
        trial = SimpleNamespace(serial=args.serial, output=args.output, seconds=item['seconds'], warmup=item['warmup'],
                                burst=item.get('burst', 1), selection=item.get('selection'))
        setattr(trial, item['scene'], fixture)
        DEVICE.trial(trial, variant, item['profile'], item['scene'], item['rate'], item['trial'])
