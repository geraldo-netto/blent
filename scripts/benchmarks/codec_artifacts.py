"""Content and provenance checks shared by codec measurement and replay tools."""
from contextlib import contextmanager
import hashlib
import json
import os
from pathlib import Path
import re
import struct
import subprocess
from tempfile import TemporaryDirectory


def document(path):
    data = path.read_bytes()
    return json.loads(data), hashlib.sha256(data).hexdigest()


def completed_selections(document):
    if document.get('completed') is not True:
        raise ValueError('expected completed codec selection')
    return document['selections']


def require_quality_match(selected):
    if selected['selected_quantizer'] is None:
        scene, encoder = selected['scene'], selected['encoder']
        raise ValueError(f'No eligible quality match for {scene} / {encoder}: '
                         'no tested quantizer met the quality floor')


def digest(path):
    with Path(path).open('rb') as source:
        return hashlib.file_digest(source, 'sha256').hexdigest()


def probe_packets(path, include_flags=False, timeout=None):
    return json.loads(probe_packet_document(path, include_flags, timeout))['packets']


def probe_packet_document(path, include_flags=False, timeout=None):
    fields = 'packet=pos,size,flags' if include_flags else 'packet=pos,size'
    command = ['ffprobe', '-v', 'error', '-show_packets', '-show_entries', fields, '-of', 'json', str(path)]
    return subprocess.check_output(command, timeout=timeout)


def packet_payloads(data, rows):
    view = memoryview(data)
    packets = []
    for row in rows:
        position, size = int(row['pos']), int(row['size'])
        if position < 0 or size <= 0 or position + size > len(data):
            raise ValueError('invalid packet byte range')
        packets.append(view[position:position + size])
    return packets


def extract_packets(path, include_flags=False, require_keyframe=False):
    rows = probe_packets(path, include_flags)
    if require_keyframe and (not rows or not rows[0].get('flags', '').startswith('K')):
        raise ValueError('fixture must begin at a random-access frame')
    return packet_payloads(Path(path).read_bytes(), rows)


@contextmanager
def fixture_output(path, *, exclusive):
    destination = Path(path)
    with TemporaryDirectory(dir=destination.parent) as directory:
        staged = Path(directory) / 'fixture'
        with staged.open('xb') as target:
            yield target
        if exclusive:
            os.link(staged, destination)
        else:
            staged.replace(destination)


def write_camera(path, packets):
    with fixture_output(path, exclusive=False) as target:
        target.write(struct.pack('!I', len(packets)))
        for packet in packets:
            if not 0 < len(packet) <= 2 * 1024 * 1024:
                raise ValueError('camera packet exceeds fixture bound')
            target.write(struct.pack('!I', len(packet)))
            target.write(packet)


def verify_file(path, sha256, size):
    if not isinstance(sha256, str) or not re.fullmatch('[0-9a-f]{64}', sha256):
        raise ValueError(f'Missing or invalid SHA-256 for {path}; run a fresh measurement')
    if not isinstance(size, int) or size <= 0 or path.stat().st_size != size:
        raise ValueError(f'Artifact byte count changed: {path}; run a fresh measurement')
    if digest(path) != sha256:
        raise ValueError(f'Artifact contents changed: {path}; run a fresh measurement')
    return path


def raw(corpus, meta, scene):
    width, height, frames = meta['width'], meta['height'], meta['frames']
    if meta['pixel_format'] != 'nv12' or min(width, height, frames, meta['fps']) <= 0:
        raise ValueError('Invalid NV12 corpus format')
    if width % 2 or height % 2:
        raise ValueError('NV12 corpus dimensions must be even')
    expected = width * height * 3 // 2 * frames
    if scene.get('bytes') != expected:
        raise ValueError('Corpus size metadata does not match format; run a fresh measurement')
    return verify_file(corpus / scene['path'], scene.get('sha256'), expected)


def reference_format(meta):
    return {key: meta[key] for key in ['width', 'height', 'frames', 'fps', 'pixel_format']}


def measurement(row, result, corpus, meta, scene):
    raw(corpus, meta, scene)
    if row.get('reference_format') != reference_format(meta):
        raise ValueError('Corpus format provenance differs; run a fresh measurement')
    diagnostics = result.with_name('decode.log')
    if not diagnostics.is_file() or diagnostics.read_text().strip():
        raise ValueError(f'Unverified decode at {result}; run a fresh measurement and retain decode.log')
    expected = (0, scene['scene'], scene['sha256'], meta['frames'])
    observed = tuple(row.get(key) for key in ['returncode', 'scene', 'reference_sha256', 'decoded_frames'])
    if observed != expected:
        raise ValueError(f'Unverified codec cache {result}; run a fresh measurement')
    stream = row.get('stream', {})
    if (stream.get('width'), stream.get('height')) != (meta['width'], meta['height']):
        raise ValueError(f'Codec geometry changed at {result}; run a fresh measurement')
    return verify_file(result.with_name('encoded.mkv'), row.get('sha256'), row.get('encoded_bytes'))


def identity(row, scene, encoder, quantizer):
    if (row.get('scene'), row.get('encoder'), row.get('quality')) != (scene, encoder, quantizer):
        raise ValueError('Selected codec identity differs from measurement; run a fresh measurement')


def selection(selected, corpus, meta):
    require_quality_match(selected)
    chosen = selected['selection']
    result = Path(chosen['path'])
    row = json.loads(result.read_text())
    if row != chosen['result']:
        raise ValueError(f'Selected result changed: {result}; run a fresh measurement')
    identity(row, selected['scene'], selected['encoder'], selected['selected_quantizer'])
    scenes = {scene['scene']: scene for scene in meta['scenes']}
    scene = scenes[selected['scene']]
    encoded = measurement(row, result, corpus, meta, scene)
    return row, encoded, scene
