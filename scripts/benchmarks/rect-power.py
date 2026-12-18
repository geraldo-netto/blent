#!/usr/bin/env python3
"""T419: balanced USB-powered local replay comparison; never controls charging."""
import argparse
import json
from pathlib import Path
import subprocess
import time
from android_device import Device
from rect_power_policy import MAX_REPLAY_SECONDS, MIN_REPLAY_SECONDS, POLL_SECONDS, require_reportable_duration

CASES = [('text', 0, 5), ('text', 0, 1), ('text', 2, 5), ('pen', 0, 60), ('pen', 2, 60)]


def power_config(seconds):
    require_reportable_duration(seconds)
    return '''buffers { size_kb: 4096 fill_policy: DISCARD }
data_sources { config { name: "android.power" android_power_config {
 battery_poll_ms: %d
 battery_counters: BATTERY_COUNTER_CAPACITY_PERCENT
 battery_counters: BATTERY_COUNTER_CHARGE
 battery_counters: BATTERY_COUNTER_CURRENT
 battery_counters: BATTERY_COUNTER_VOLTAGE
} } }
duration_ms: %d
''' % (POLL_SECONDS * 1000, (seconds + 90) * 1000)


def stop_trace(device, pid):
    device.capture('shell', 'kill', '-INT', str(pid))
    deadline = time.monotonic() + 8
    while time.monotonic() < deadline:
        alive = device.run('shell', 'kill', '-0', str(pid), check=False, capture_output=True, timeout=5)
        if alive.returncode:
            return
        time.sleep(.2)
    raise TimeoutError('Perfetto did not finish flushing its trace')


def case(device, args, index, specification):
    scene, codec, rate = specification
    folder = args.output / f'{index:02d}-{scene}-{codec}-{rate}'
    folder.mkdir()
    config = power_config(args.seconds)
    (folder / 'power.pbtxt').write_text(config)
    remote = f'/data/misc/perfetto-traces/blent-t419-power-{index:02d}.pftrace'
    started = device.run('shell', 'perfetto', '--txt', '--background-wait',
                      '-c', '-', '-o', remote, input=config, text=True, capture_output=True)
    pid = int(started.stdout.strip())
    (folder / 'trace-start.json').write_text(json.dumps(dict(pid=pid, stdout=started.stdout, stderr=started.stderr)))
    command = ['python3', str(Path(__file__).with_name('rect-device.py')),
               '--serial', args.serial, '--fixtures', str(args.fixtures), '--provenance', str(args.provenance),
               '--output', str(folder / 'replay'), '--scenes', scene, '--codecs', str(codec),
               '--seconds', str(args.seconds), '--warmup', '4', '--repeats', '1', '--sample-period', '30']
    if rate == 1:
        command += ['--text-rate', '1']
    (folder / 'command.json').write_text(json.dumps(command, indent=2) + '\n')
    try:
        with (folder / 'replay.log').open('w') as log:
            subprocess.run(command, check=True, timeout=args.seconds + 75, stdout=log, stderr=subprocess.STDOUT)
    finally:
        stop_trace(device, pid)
        device.capture('pull', remote, str(folder / 'power.pftrace'))
        device.capture('shell', 'rm', remote)
    print(index, specification, 'complete', flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--serial', required=True)
    parser.add_argument('--fixtures', type=Path, required=True)
    parser.add_argument('--provenance', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--seconds', type=int, default=480,
                        help=f'replay length in seconds ({MIN_REPLAY_SECONDS}–{MAX_REPLAY_SECONDS})')
    args = parser.parse_args()
    try:
        require_reportable_duration(args.seconds)
    except ValueError as error:
        parser.error(str(error))
    args.output.mkdir()
    order = CASES + list(reversed(CASES))
    (args.output / 'plan.json').write_text(json.dumps(dict(seconds=args.seconds, order=order,
        boundary='Local files; USB remains plugged in. Signed battery current is net battery flow, not total device power.'), indent=2) + '\n')
    device = Device(args.serial)
    for index, specification in enumerate(order):
        case(device, args, index, specification)


if __name__ == '__main__':
    main()
