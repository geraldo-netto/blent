"""Run separate baseline/candidate decoder APKs; never replace the Blent APK."""
import base64
from datetime import datetime, timezone
import itertools
import json
from android_device import Device

VARIANTS = [('baseline', 'legacy'), ('candidate', 'legacy'), ('candidate', 'sync-normal'),
            ('candidate', 'callback-legacy'), ('candidate', 'callback-supported'),
            ('candidate', 'callback-supported1'), ('candidate', 'callback-unhinted')]
INPUT_VARIANTS = [('candidate', 'socket-heap'), ('candidate', 'socket-direct')]


def wait_result(device, package, seconds):
    return device.wait_json(package, 'files/result.json', transport=('exec-out',), seconds=seconds,
                            interval=1, partial=True, message='decoder activity did not finish')


def logs(device, package, folder):
    pid = device.capture('shell', 'pidof', package).strip()
    if pid.isdigit():
        (folder / 'android.log').write_text(device.capture('logcat', '-d', '--pid', pid, '-v', 'threadtime', '-s',
                                                   'BlentDecoderBench:I', 'AndroidRuntime:E'))


def selection_args(args):
    selection = getattr(args, 'selection', None)
    if selection is None:
        return []
    value = base64.b64encode(json.dumps(selection).encode()).decode()
    return ['--es', 'selection', value]


def trial(args, variant, profile, scene, rate, number):
    folder = args.output / f'{scene}-{rate}-{number}-{variant}-{profile}'
    folder.mkdir()
    package = f'com.blent.decoderbench.{variant}'
    device = Device(args.serial)
    device.upload(package, getattr(args, scene), 'files/stream.bin')
    device.run('shell', 'run-as', package, 'rm', '-f', 'files/result.json', capture_output=True)
    (folder / 'battery-before.txt').write_text(device.battery())
    started = datetime.now(timezone.utc).isoformat()
    device.launch(folder, '-S', '-W', '-n', f'{package}/com.blent.benchmark.MainActivity',
                      '--ez', 'run', 'true', '--es', 'profile', profile, '--ei', 'rate', str(rate),
                      '--ei', 'seconds', str(args.seconds), '--ei', 'warmup', str(args.warmup),
                      '--ei', 'burst', str(getattr(args, 'burst', 1)), *selection_args(args))
    result = wait_result(device, package, args.seconds + args.warmup + 20)
    result.update(variant=variant, scene=scene, trial=number, host_started_utc=started,
                  host_finished_utc=datetime.now(timezone.utc).isoformat())
    (folder / 'result.json').write_text(json.dumps(result, indent=2) + '\n')
    (folder / 'battery-after.txt').write_text(device.battery())
    (folder / 'thermal-after.txt').write_text(device.thermal())
    logs(device, package, folder)
    if not result.get('completed'):
        raise RuntimeError(f'incomplete decoder trial; inspect {folder}')
    print(f'{scene} {rate}fps #{number}: {variant}/{profile}: {result["stats"]["rendered"]}/{result["sent"]} callbacks', flush=True)


def run(args):
    args.output.mkdir()
    device = Device(args.serial)
    metadata = dict(serial=args.serial, seconds=args.seconds, warmup=args.warmup, trials=args.trials, variants=args.variants,
                    adb=device.version(),
                    fingerprint=device.fingerprint())
    (args.output / 'metadata.json').write_text(json.dumps(metadata, indent=2) + '\n')
    for number in range(args.trials):
        for case, (scene, rate) in enumerate(itertools.product(['motion', 'static'], [60, 5])):
            order = args.variants if (number + case) % 2 else list(reversed(args.variants))
            for variant, profile in order:
                trial(args, variant, profile, scene, rate, number)
    # The Activity finishes its own task. Never relaunch another Activity here:
    # the user may have chosen a different app just after measurement completed.
