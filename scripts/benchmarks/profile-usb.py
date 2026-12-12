#!/usr/bin/env python3
"""T479: raw NV12 submission → encoder → USB → decoder callback → host ACK.

Separate replay APK/route; does not attach a capture display or alter preferences.
"""
import argparse
import hashlib
import json
from pathlib import Path
import struct
import profile_process as owned
import time
from android_device import Device
import codec_artifacts
import decoder_device as DEVICE
import decoder_plan as PLAN
import profile_usb_pipeline as PIPELINE
from profile_usb_wire import replay_session

PACKAGE = 'com.blent.decoderbench.candidate'


def validate(rows, meta):
    scenes = {scene['scene'] for scene in meta['scenes']}
    for row in rows:
        if row['scene'] not in scenes or row['encoder'] not in ['libx264', 'h264_vaapi', 'h264_vaapi_baseline']:
            raise ValueError('unsupported isolated USB trial')
        if row['rate'] not in [1, 5, 60] or not 2 <= row['seconds'] <= 12:
            raise ValueError('unbounded replay workload')
        if row['rate'] * row['seconds'] > meta['frames']:
            raise ValueError('replay exceeds verified corpus')


def stream(device, args, row, meta, policy, connection, acks, folder, phases):
    for number in range(2):
        acks.wait_ready(number + 1)
        phase_folder = folder / f'phase-{number}'
        phase_folder.mkdir()
        observed = PIPELINE.phase(args, row, meta, policy, connection, acks,
                                  number * row['rate'] * row['seconds'], phase_folder)
        phases.append(observed)
        # Allow outstanding callbacks before a controlled decoder restart.
        time.sleep(.3)
        connection.sendall(struct.pack('!I', 1 if number == 0 else 2))
    replay = DEVICE.wait_result(device, PACKAGE, 25, 'files/result.json')
    if not replay.get('completed') or acks.failure:
        raise RuntimeError(f'incomplete replay: {replay.get("error", acks.failure)}')
    return dict(phases=phases, acknowledgements=acks.rows, setups=acks.ready, android=replay)


def trial(args, row, meta, policy, number):
    device = Device(args.serial)
    device.require_foreground()
    folder = args.output / f'trial-{number:03d}'
    folder.mkdir()
    (folder / 'request.json').write_text(json.dumps(row, indent=2) + '\n')
    (folder / 'battery-before.txt').write_text(device.battery())
    metadata = dict(width=meta['width'], height=meta['height'], fps=meta['fps'], mime='video/avc', selection=row['selection'])
    phases, acks = [], None
    try:
        with replay_session(device, PACKAGE, metadata, folder, accept_timeout=5, io_timeout=4) as (connection, acks):
            result = stream(device, args, row, meta, policy, connection, acks, folder, phases)
    finally:
        if acks is not None:
            evidence = dict(phases=phases, acknowledgements=acks.rows, setups=acks.ready, error=acks.failure)
            (folder / 'session-observation.json').write_text(json.dumps(evidence, indent=2) + '\n')
    (folder / 'result.json').write_text(json.dumps(result, indent=2) + '\n')
    (folder / 'battery-after.txt').write_text(device.battery())
    (folder / 'thermal-after.txt').write_text(device.thermal())
    DEVICE.logs(device, PACKAGE, folder)
    print(number, row['scene'], row['rate'], row['encoder'], len(acks_rows(result)), 'ACKs', flush=True)


def acks_rows(result):
    rows = result['acknowledgements']
    expected = sum(len(phase['frames']) for phase in result['phases'])
    sequences = [row['sequence'] for row in rows]
    if len(set(sequences)) != len(rows) or any(seq < 1 or seq > expected for seq in sequences):
        raise ValueError('duplicate or unrelated ACK')
    if len(rows) < expected * .9:
        raise ValueError('insufficient rendered frames')
    return rows


def run(args):
    meta = json.loads((args.corpus / 'metadata.json').read_text())
    rows = json.loads(args.plan.read_text())
    validate(rows, meta)
    args.output.mkdir()
    provenance = json.loads(args.provenance.read_text())
    PLAN.verify_apk(args.serial, provenance)
    policies = PIPELINE.policies(meta['fps'], 20000, 18)
    for scene in meta['scenes']:
        codec_artifacts.raw(args.corpus, meta, scene)
    scripts = Path(__file__).parent
    sources = [Path(__file__), Path(PIPELINE.__file__), Path(PLAN.__file__), Path(DEVICE.__file__),
               Path(codec_artifacts.__file__), scripts / 'codec_latency.py', scripts / 'codec_host.py',
               scripts / 'profile_usb_wire.py']
    source_hashes = {path.name: hashlib.sha256(path.read_bytes()).hexdigest() for path in sources}
    archive_sources(args.output, sources)
    metadata = dict(corpus=meta, plan=rows, provenance=provenance, policies=policies, scripts=source_hashes,
                    ffmpeg=owned.output(['ffmpeg', '-version']).decode(),
                    boundary='host raw-write admission to Android callback ACK received on host; no capture/compositor/optical timing')
    (args.output / 'metadata.json').write_text(json.dumps(metadata, indent=2) + '\n')
    for number, row in enumerate(rows):
        trial(args, row, meta, policies[row['encoder']], number)


def archive_sources(output, sources):
    folder = output / 'sources'
    folder.mkdir()
    for source in sources:
        (folder / source.name).write_bytes(source.read_bytes())


def main():
    import probe_install
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--serial', required=True)
    parser.add_argument('--corpus', type=Path, required=True)
    parser.add_argument('--plan', type=Path, required=True)
    parser.add_argument('--provenance', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--vaapi-device', default='/dev/dri/renderD128')
    parser.add_argument('--apk', type=Path, required=True)
    args = parser.parse_args()
    package = json.loads(args.provenance.read_text())['package']
    if package not in {PACKAGE}:
        parser.error('unexpected decoder probe')
    with probe_install.interruptible(), probe_install.probe(args.serial, package, args.apk):
        run(args)


if __name__ == '__main__':
    main()
