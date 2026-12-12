#!/usr/bin/env python3
"""T607: native ART camera chunk sweep; profile APK only, no sensors."""
import argparse
import json
from pathlib import Path
import statistics
from android_device import Device, PROFILE_PACKAGE as PACKAGE
from camera_chunk_profile import verify_source, wait_result



def counter(row, key, after='settled_after'):
    before, final = row['before'].get(key), row[after].get(key)
    if before is None or final is None:
        return None
    return int(final) - int(before)


def summary(data):
    groups = {}
    for row in data['rows']:
        row['allocated_bytes'] = counter(row, 'art.gc.bytes-allocated')
        row['gc_count'] = counter(row, 'art.gc.gc-count', 'after')
        row['gc_time_ms'] = counter(row, 'art.gc.gc-time', 'after')
        groups.setdefault(row['chunk'], []).append(row)
    keys = ['elapsed_ns', 'cpu_ns', 'allocated_bytes', 'gc_count', 'gc_time_ms', 'write_calls',
            'peak_staging_bytes', 'retained_buffer_bytes', 'wire_bytes']
    return {chunk: {key: statistics.median(r[key] for r in rows) for key in keys}
            for chunk, rows in sorted(groups.items())}


def run(args):
    hashes = verify_source()
    args.output.mkdir(parents=True)
    device = Device(args.serial, timeout=20)
    metadata = dict(sources=hashes, fingerprint=device.fingerprint(), apk_sha256=device.apk_sha256(PACKAGE))
    device.capture('shell', 'am', 'force-stop', PACKAGE)
    device.capture('shell', 'run-as', PACKAGE, 'rm', '-f', 'files/camera-chunks.json')
    try:
        device.capture('shell', 'am', 'start', '-W', '-n', PACKAGE + '/com.blent.CameraChunkProfileActivity')
        data = wait_result(device)
        result = dict(metadata=metadata, measurements=data, summary=summary(data))
        (args.output / 'results.json').write_text(json.dumps(result, indent=2) + '\n')
        print(json.dumps(result['summary'], indent=2))
    finally:
        device.capture('shell', 'am', 'force-stop', PACKAGE)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--serial', required=True)
    parser.add_argument('--output', type=Path, required=True)
    run(parser.parse_args())


if __name__ == '__main__':
    main()
