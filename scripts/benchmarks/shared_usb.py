"""T418 matched conversion/encode/USB/render-callback-ACK replay, not optical latency."""
import json
import subprocess
import time
from profile_usb_wire import replay_session
import shared_worker_settings as workers

PACKAGE = 'com.blent.decoderbench.candidate'
CHOICE = dict(name='c2.unisoc.avc.decoder', stream=dict(codec='h264', profile='baseline', level=50, depth=8),
              low_latency=False, operating_rate=120)


def one(device, args, repeat, mode):
    prefix = args.output / f'{repeat}-{mode}'
    metadata = dict(width=1280, height=800, fps=60, mime='video/avc',
                    selection=dict(decoder_protocol=2, decoder_selection=CHOICE))
    with replay_session(device, PACKAGE, metadata, prefix.parent, accept_timeout=10, io_timeout=10,
                        launch_name=prefix.with_suffix('.launch').name) as (connection, acks):
        acks.wait_ready(1)
        command = [str(args.directory / 'target/release/blent-shared-encode-bench'),
            str(args.directory / 'producer'), mode, '1280', '800', str(args.frames),
            str(args.conversion_workers), str(args.encoder_workers),
            str(prefix.with_suffix('.h264')), str(connection.fileno())]
        with prefix.with_suffix('.log').open('w') as log:
            output = subprocess.check_output(command, pass_fds=(connection.fileno(),),
                stderr=log, text=True, timeout=25)
        time.sleep(1)
        host = json.loads(output)
        android = json.loads(device.capture('shell', 'run-as', PACKAGE, 'cat', 'files/result.json'))
        result = dict(repeat=repeat, mode=mode, host=host, acks=acks.rows, setups=acks.ready,
                      android=android, error=acks.failure)
        prefix.with_suffix('.json').write_text(json.dumps(result, indent=2) + '\n')
        measured = {row['sequence'] + 1 for row in host['frames']}
        received = {row['sequence'] for row in acks.rows}
        if not measured.issubset(received):
            raise RuntimeError('missing ACK for measured frame')
        if not android.get('completed') or acks.failure:
            raise RuntimeError(f'Incomplete replay: {android.get("error", acks.failure)}')
    print(repeat, mode, len(acks.rows), 'ACKs', flush=True)
    return workers.receipt(args, host)


def validate_bounds(args):
    return 1 <= args.frames <= 600 and 1 <= args.repeats <= 10 and workers.valid(args)
