"""T817: local stock FFmpeg camera decode/readback replay; no camera devices.
Usage: camera-decode.py OUTPUT [--frames 60] [--pairs 3]
Synthetic sources and evidence stay under OUTPUT. No downloads or installation.
"""
import hashlib
import signal
import profile_process as owned
from pathlib import Path
import resource
import statistics
import subprocess
import threading
import time
import codec_artifacts as artifacts
from benchmark_stats import capped_index_percentile


def source(root, width, height, frames, fps=30):
    if fps not in (30, 60):
        raise ValueError('replay rate must be 30 or 60')
    path = root / f'{width}x{height}.h264'
    owned.output(['ffmpeg', '-nostdin', '-hide_banner', '-loglevel', 'error', '-y', '-f', 'lavfi', '-i', f'testsrc2=size={width}x{height}:rate={fps}', '-frames:v', str(frames), '-c:v', 'libx264', '-preset', 'ultrafast', '-tune', 'zerolatency', '-threads', '1', '-x264-params', f'aud=1:keyint={fps}', '-f', 'h264', str(path)])
    raw = path.read_bytes()
    packets = artifacts.probe_packets(path)
    return artifacts.packet_payloads(raw, packets)


def command(width, height, mode, rotation):
    prefix = ['ffmpeg', '-nostdin', '-hide_banner', '-loglevel', 'error', '-max_alloc', '67108864', '-max_pixels', str(((width+63)//64*64)*((height+63)//64*64)), '-filter_threads', '1', '-threads', '1', '-flags', 'low_delay', '-probesize', '32', '-analyzeduration', '0']
    if mode != 'software':
        prefix += ['-hwaccel', 'vaapi', '-hwaccel_device', mode.split(':')[0], '-hwaccel_output_format', 'vaapi']
    filters = ('transpose=clock,' if rotation else '') + f'scale={width}:{height}:force_original_aspect_ratio=decrease,pad={width}:{height}:(ow-iw)/2:(oh-ih)/2,format=yuv420p'
    if mode.endswith(':scale'):
        assert not rotation
        filters = f'scale_vaapi=w={width}:h={height}:format=nv12,hwdownload,format=nv12,format=yuv420p'
    elif mode != 'software':
        filters = 'hwdownload,format=nv12,' + filters
    return prefix + ['-f', 'h264', '-i', 'pipe:0', '-an', '-vf', filters, '-threads', '1', '-f', 'rawvideo', '-pix_fmt', 'yuv420p', 'pipe:1']


def read_frame(stream, buffer):
    offset = 0
    while offset < len(buffer):
        count = stream.readinto(buffer[offset:])
        if not count:
            if offset:
                raise ValueError(f'truncated camera frame: read {offset} of {len(buffer)} bytes')
            return False
        offset += count
    return True


def feed(process, packets, sent, started, fps):
    try:
        for index, packet in enumerate(packets):
            due = started + index * 1_000_000_000 // fps
            time.sleep(max(0, (due-time.monotonic_ns()) / 1e9))
            sent.append(time.monotonic_ns())
            process.stdin.write(packet)
            process.stdin.flush()
    except BrokenPipeError:
        pass
    finally:
        try:
            process.stdin.close()
        except BrokenPipeError:
            pass  # Buffered close may flush again after the decoder exits.


class FrameDigest:
    """Count distinct full frames while retaining the stream digest for comparison."""
    def __init__(self):
        self.stream = hashlib.sha256()
        self.unique = set()

    def update(self, frame):
        self.stream.update(frame)
        self.unique.add(hashlib.sha256(frame).digest())

    def cadence(self, received):
        if len(received) < 2 or received[-1] <= received[0]:
            return None
        return (len(self.unique) - 1) * 1e9 / (received[-1] - received[0])


def read_frames(process, size, received, rss, digest, sink=None):
    if size <= 0:
        raise ValueError('camera frame size must be positive')
    # The reader owns one full frame. Hashing borrows it only through the call.
    frame = memoryview(bytearray(size))
    while read_frame(process.stdout, frame):
        if sink is not None:
            sink(frame)
        received.append(time.monotonic_ns())
        digest.update(frame)
        try:
            status = Path(f'/proc/{process.pid}/status').read_text()
            rss.append(int(status.split('VmRSS:')[1].split()[0]))
        except (FileNotFoundError, IndexError):
            pass


def replay(root, packets, width, height, mode, rotation, serial, fps=30, sink=None):
    if fps not in (30, 60):
        raise ValueError('replay rate must be 30 or 60')
    cmd = command(width, height, mode, rotation)
    errors = root / f'run-{serial}.stderr'
    before = resource.getrusage(resource.RUSAGE_CHILDREN)
    sent, received, rss = [], [], []
    digest = FrameDigest()
    started = time.monotonic_ns()
    with errors.open('wb') as log:
        process = owned.start(cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=log)
        writer = threading.Thread(target=feed, args=(process, packets, sent, started, fps))
        timer = threading.Timer(len(packets)/fps+10, owned.signal_group, args=(process, signal.SIGKILL))
        try:
            writer.start()
            timer.start()
            read_frames(process, width*height*3//2, received, rss, digest, sink)
            timer.cancel()
            timer.join()
            status = owned.wait(process, timeout=2)
        finally:
            timer.cancel()
            if timer.ident is not None:
                timer.join()
            try:
                owned.stop(process)
            finally:
                if writer.ident is not None:
                    writer.join()
                owned.close_pipes(process)
    after = resource.getrusage(resource.RUSAGE_CHILDREN)
    ages = sorted((at-sent[i])/1e6 for i, at in enumerate(received))
    return dict(command=cmd, mode=mode, rotation=rotation, width=width, height=height,
                returncode=status, frames=len(received), input_frames=len(packets),
                fps=fps, unique_frames=len(digest.unique), unique_fps=digest.cadence(received),
                sha256=digest.stream.hexdigest(), startup_ms=(received[0]-started)/1e6 if received else None,
                age_p50_ms=statistics.median(ages) if ages else None,
                age_p95_ms=capped_index_percentile(ages, 95) if ages else None,
                cpu_ms=((after.ru_utime+after.ru_stime)-(before.ru_utime+before.ru_stime))*1000,
                rss_peak_kib=max(rss,default=0), stderr=errors.read_text())


def modes_for(rotation):
    modes = ['software', '/dev/dri/renderD128', '/dev/dri/renderD129']
    return modes if rotation else modes + ['/dev/dri/renderD128:scale', '/dev/dri/renderD129:scale']
