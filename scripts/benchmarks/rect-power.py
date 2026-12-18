#!/usr/bin/env python3
"""T419: balanced USB-powered local replay comparison; never controls charging."""
import argparse
import json
from pathlib import Path
import subprocess
from android_device import Device
from perfetto_trace import TRACE_BUFFER_KIB, capture
from rect_power_policy import MAX_REPLAY_SECONDS, MIN_REPLAY_SECONDS, POLL_SECONDS, require_reportable_duration

TRACE_PADDING_SECONDS = 90

CASES = [('text', 0, 5), ('text', 0, 1), ('text', 2, 5), ('pen', 0, 60), ('pen', 2, 60)]


def power_config(seconds):
    require_reportable_duration(seconds)
    return '''buffers { size_kb: %d fill_policy: DISCARD }
data_sources { config { name: "android.power" android_power_config {
 battery_poll_ms: %d
 battery_counters: BATTERY_COUNTER_CAPACITY_PERCENT
 battery_counters: BATTERY_COUNTER_CHARGE
 battery_counters: BATTERY_COUNTER_CURRENT
 battery_counters: BATTERY_COUNTER_VOLTAGE
} } }
duration_ms: %d
''' % (TRACE_BUFFER_KIB, POLL_SECONDS * 1000, (seconds + TRACE_PADDING_SECONDS) * 1000)


def run_replay(args, folder, specification):
    scene, codec, rate = specification
    command = ['python3', str(Path(__file__).with_name('rect-device.py')),
               '--serial', args.serial, '--fixtures', str(args.fixtures), '--provenance', str(args.provenance),
               '--output', str(folder / 'replay'), '--scenes', scene, '--codecs', str(codec),
               '--seconds', str(args.seconds), '--warmup', '4', '--repeats', '1', '--sample-period', '30']
    if rate == 1:
        command += ['--text-rate', '1']
    (folder / 'command.json').write_text(json.dumps(command, indent=2) + '\n')
    with (folder / 'replay.log').open('w') as log:
        subprocess.run(command, check=True, timeout=args.seconds + 75, stdout=log, stderr=subprocess.STDOUT)


def case(device, args, index, specification):
    scene, codec, rate = specification
    folder = args.output / f'{index:02d}-{scene}-{codec}-{rate}'
    folder.mkdir()
    with capture(device, folder, args.seconds + TRACE_PADDING_SECONDS, power_config(args.seconds)):
        run_replay(args, folder, specification)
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
