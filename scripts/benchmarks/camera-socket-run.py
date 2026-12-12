#!/usr/bin/env python3
"""T607: own and retire the ADB route for a byte-checked encoded replay."""
import argparse
import json
from pathlib import Path
import profile_process as owned
import time
from android_device import Device, PROFILE_PACKAGE as PACKAGE
from camera_chunk_profile import verify_source, wait_result

ROOT = Path(__file__).resolve().parent


def port_file(path, process):
    deadline = time.monotonic() + 10
    while not path.exists():
        assert process.poll() is None, 'receiver failed before readiness'
        if time.monotonic() >= deadline:
            raise TimeoutError('receiver not ready')
        time.sleep(.05)
    return int(path.read_text())


def cleanup(device, remote, local, process):
    try:
        if remote:
            mappings = device.capture('reverse', '--list').splitlines()
            if any(row.split()[1:] == [remote, local] for row in mappings):
                device.capture('reverse', '--remove', remote)
    finally:
        owned.stop(process, grace=5)
    device.capture('shell', 'am', 'force-stop', PACKAGE)
    device.capture('shell', 'rm', '-f', '/data/local/tmp/blent-t607-replay.bin')


def run(args):
    args.output.mkdir(parents=True)
    sources = verify_source()
    device = Device(args.serial, timeout=20)
    command = ['python3', str(ROOT / 'camera-socket.py'), '--fixture', str(args.fixture), '--output', str(args.output)]
    if args.trace:
        command = ['strace', '-c', '-e', 'trace=read,write,recvfrom,sendto', '-o', str(args.output / 'syscalls.txt')] + command
    process = owned.start(command)
    remote, local = None, None
    try:
        local = 'tcp:' + str(port_file(args.output / 'port', process))
        remote = 'tcp:' + device.capture('reverse', 'tcp:0', local).strip()
        device.capture('push', str(args.fixture), '/data/local/tmp/blent-t607-replay.bin')
        device.capture('shell', 'run-as', PACKAGE, 'cp', '/data/local/tmp/blent-t607-replay.bin', 'files/camera-replay.bin')
        device.capture('shell', 'am', 'force-stop', PACKAGE)
        device.capture('shell', 'run-as', PACKAGE, 'rm', '-f', 'files/camera-chunks.json')
        device.capture('shell', 'am', 'start', '-W', '-n', PACKAGE + '/com.blent.CameraChunkProfileActivity', '--ei', 'port', remote[4:])
        data = wait_result(device)
        if owned.wait(process, timeout=10, grace=5) != 0:
            raise RuntimeError('camera replay receiver failed')
        (args.output / 'android.json').write_text(json.dumps(data, indent=2) + '\n')
        metadata = dict(traced=args.trace, sources=sources, apk_sha256=device.apk_sha256(PACKAGE))
        (args.output / 'metadata.json').write_text(json.dumps(metadata, indent=2) + '\n')
        print('completed 40 byte-exact replay trials', flush=True)
    finally:
        cleanup(device, remote, local, process)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--serial', required=True)
    parser.add_argument('--fixture', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--trace', action='store_true')
    run(parser.parse_args())


if __name__ == '__main__':
    main()
