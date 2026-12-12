"""T400: preserve selected encoded access units in versioned decoder fixtures."""
import codec_artifacts as ARTIFACTS
import re
import struct
import subprocess

MIMES = dict(h264='video/avc', hevc='video/hevc', vp9='video/x-vnd.on2.vp9', av1='video/av01')


def elementary(source, codec, target):
    command = ['ffmpeg', '-nostdin', '-hide_banner', '-loglevel', 'warning', '-i', str(source), '-map', '0:v:0', '-c:v', 'copy']
    if codec in ['h264', 'hevc']:
        command += ['-bsf:v', f'{codec}_mp4toannexb,{codec}_metadata=aud=insert', '-f', codec]
    else:
        command += ['-f', 'ivf']
    subprocess.run(command + [str(target)], check=True, capture_output=True)
    return command + [str(target)]


def annex_frames(path):
    return ARTIFACTS.extract_packets(path, include_flags=True, require_keyframe=True)


def ivf_frames(path):
    data = memoryview(path.read_bytes())
    if data[:4] != b'DKIF' or struct.unpack_from('<H', data, 6)[0] != 32:
        raise ValueError('invalid IVF header')
    offset, frames = 32, []
    while offset < len(data):
        size, _ = struct.unpack_from('<IQ', data, offset)
        offset += 12
        end = offset + size
        if size == 0 or end > len(data):
            raise ValueError('truncated IVF frame')
        frames.append(data[offset:end])
        offset = end
    return frames


def config_for(frame, codec):
    if codec not in ['h264', 'hevc']:
        return b''  # VP9/AV1 initialization is present in the first keyframe.
    starts = list(re.finditer(b'\x00\x00(?:\x00)?\x01', frame))
    required = [7, 8] if codec == 'h264' else [32, 33, 34]
    chunks = {}
    for index, start in enumerate(starts):
        end = starts[index + 1].start() if index + 1 < len(starts) else len(frame)
        if start.end() >= end:
            raise ValueError('empty Annex B NAL')
        nal = frame[start.end()]
        kind = nal & 31 if codec == 'h264' else (nal >> 1) & 63
        if kind in required:
            chunks[kind] = frame[start.start():end]
    if set(chunks) != set(required):
        raise ValueError(f'missing parameter sets: {set(required) - set(chunks)}')
    return b''.join(chunks[kind] for kind in required)


def fixture_header(mime, meta, count):
    if mime not in MIMES.values():
        raise ValueError('unsupported fixture MIME')
    limits = [('width', 16, 8192), ('height', 16, 8192), ('fps', 1, 90), ('frames', 1, 600)]
    for key, low, high in limits:
        if type(meta[key]) is not int or not low <= meta[key] <= high:
            raise ValueError(f'fixture {key} outside replay bounds')
    name = mime.encode('ascii')
    return (b'USDB0002' + struct.pack('>4IH', meta['width'], meta['height'], meta['fps'], count, len(name)) + name)


def write_fixture(path, mime, meta, config, frames):
    if len(frames) != meta['frames']:
        raise ValueError('encoded frame count differs from quality corpus')
    header = fixture_header(mime, meta, len(frames))
    if not config and mime in ('video/avc', 'video/hevc'):
        raise ValueError('missing decoder configuration')
    if any(not frame for frame in frames):
        raise ValueError('empty replay frame')
    total = len(header) + 4 * (1 + len(frames)) + len(config) + sum(map(len, frames))
    if total > 64 * 1024 * 1024:
        raise ValueError('fixture exceeds replay byte limit')
    with ARTIFACTS.fixture_output(path, exclusive=True) as output:
        output.write(header)
        for packet in [config, *frames]:
            if len(packet) > 8 * 1024 * 1024:
                raise ValueError('codec sample exceeds fixture bound')
            output.write(struct.pack('>I', len(packet)))
            output.write(packet)
