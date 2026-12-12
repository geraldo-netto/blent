"""Generate a stock-FFmpeg Annex-B fixture for the separate Android decoder replay."""
import hashlib
import json
from codec_fixtures import config_for, write_fixture
import subprocess
import codec_artifacts as artifacts


def generate(args):
    stream = args.output.with_suffix('.h264')
    video = ('testsrc2=size=1280x800:rate=60' if args.scene == 'motion'
             else 'color=c=0x203040:size=1280x800:rate=60,drawgrid=width=80:height=50:thickness=1:color=white@0.5')
    command = ['ffmpeg', '-hide_banner', '-loglevel', 'warning', '-f', 'lavfi', '-i', video, '-frames:v', '360',
               '-c:v', 'libx264', '-preset', 'veryfast', '-tune', 'zerolatency', '-crf', '18', '-g', '60', '-bf', '0',
               '-x264-params', 'aud=1:repeat-headers=1', '-pix_fmt', 'yuv420p', '-f', 'h264', str(stream)]
    subprocess.run(command, check=True)
    packets = artifacts.probe_packets(stream)
    data = stream.read_bytes()
    frames = artifacts.packet_payloads(data, packets)
    config = config_for(frames[0], 'h264')
    write_fixture(args.output, 'video/avc', dict(width=1280, height=800, fps=60, frames=360), config, frames)
    metadata = dict(command=command, ffmpeg=subprocess.check_output(['ffmpeg', '-version'], text=True), scene=args.scene,
                    fixture_sha256=hashlib.sha256(args.output.read_bytes()).hexdigest(), stream_sha256=hashlib.sha256(data).hexdigest(), frames=len(frames))
    args.output.with_suffix('.json').write_text(json.dumps(metadata, indent=2) + '\n')
