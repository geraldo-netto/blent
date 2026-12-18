"""T1221: locked offline syn frontend with an explicit source-record contract."""
from dataclasses import dataclass
from functools import lru_cache
import hashlib
import json
import os
from pathlib import Path
import struct
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1] / 'rust-source'


@dataclass(frozen=True)
class RustRecord:
    kind: str
    name: str
    first: int
    last: int
    start: int
    end: int
    guards: list
    test_only: bool
    detail: dict | None


@lru_cache(maxsize=1)
def executable():
    inputs = sorted(ROOT.glob('src/*.rs')) + [ROOT / 'Cargo.toml', ROOT / 'Cargo.lock']
    digest = hashlib.sha256(b''.join(path.read_bytes() for path in inputs)).hexdigest()
    cache = Path(os.environ.get('XDG_CACHE_HOME') or Path.home() / '.cache') / 'blent-rust-source' / digest
    binary = cache / 'debug' / ('blent-rust-source.exe' if os.name == 'nt' else 'blent-rust-source')
    if not binary.is_file():
        subprocess.run(['cargo', 'build', '--offline', '--locked', '--manifest-path', str(ROOT / 'Cargo.toml'),
                        '--target-dir', str(cache)], check=True, stdout=subprocess.DEVNULL)
    return binary


MAGIC = b'BLENT-RUST-SOURCE-2\n'
UNIT_COUNT = 32
UNIT_BYTES = 1 << 20
REQUEST_BYTES = 4 << 20
RESULT_BYTES = 4 << 20
RESPONSE_BYTES = 16 << 20


def batches(sources):
    batch = []
    length = 0
    for label, source in sources:
        if len(source) > UNIT_BYTES:
            raise ValueError(f'{label}: Rust source exceeds its byte grant')
        raw = source.encode('utf-8')
        if len(raw) > UNIT_BYTES:
            raise ValueError(f'{label}: Rust source exceeds its byte grant')
        if len(batch) == UNIT_COUNT or length + len(raw) > REQUEST_BYTES:
            yield batch
            batch = []
            length = 0
        batch.append((label, raw))
        length += len(raw)
    if batch:
        yield batch


def write_request(request, batch):
    request.write(MAGIC)
    request.write(struct.pack('>I', len(batch)))
    for _, source in batch:
        request.write(struct.pack('>I', len(source)))
        request.write(source)
    request.seek(0)


def read_exact(pipe, size):
    data = pipe.read(size)
    if len(data) != size:
        raise ValueError('truncated Rust source response')
    return data


def decode_slot(output, ordinal, remaining):
    received, size = struct.unpack('>II', read_exact(output, 8))
    if received != ordinal:
        raise ValueError('unexpected Rust source response ordinal')
    if size > RESULT_BYTES or size > remaining:
        raise ValueError('Rust source response exceeds its byte grant')
    result = json.loads(read_exact(output, size))
    if result['version'] != 1:
        raise ValueError('unsupported Rust source record version')
    return tuple(RustRecord(**row) for row in result['records']), size


def read_response(output, batch):
    magic = read_exact(output, len(MAGIC))
    count, = struct.unpack('>I', read_exact(output, 4))
    if magic != MAGIC or count != len(batch):
        raise ValueError('unexpected Rust source response header')
    remaining = RESPONSE_BYTES
    results = []
    for ordinal, (label, _) in enumerate(batch):
        try:
            result, size = decode_slot(output, ordinal, remaining)
        except (ValueError, KeyError, TypeError) as error:
            raise ValueError(f'{label}: {error}') from error
        remaining -= size
        results.append((label, result))
    if output.read(1):
        raise ValueError('trailing bytes in Rust source response')
    return results


def receipt(child, batch, diagnostics):
    try:
        records = read_response(child.stdout, batch)
        if child.wait() != 0:
            raise ValueError('Rust source process failed')
    except BaseException as error:
        if child.poll() is None:
            child.kill()
        child.wait()
        if isinstance(error, ValueError):
            diagnostics.seek(0)
            message = diagnostics.read(4096).decode('utf-8', errors='replace').strip()
            if message:
                raise ValueError(f'{error}\n{message}') from error
        raise
    return records


def batch_records(sources):
    for batch in batches(sources):
        with tempfile.TemporaryFile() as request, tempfile.TemporaryFile() as diagnostics:
            write_request(request, batch)
            with subprocess.Popen([str(executable())], stdin=request,
                                  stdout=subprocess.PIPE, stderr=diagnostics) as child:
                records = receipt(child, batch, diagnostics)
        del batch
        yield from records
        del records


def read_source(root, path):
    with (root / path).open('rb') as handle:
        raw = handle.read(UNIT_BYTES + 1)
    if len(raw) > UNIT_BYTES:
        raise ValueError(f'{path}: Rust source exceeds its byte grant')
    # Match the source tools' text-mode line endings while reading bounded bytes.
    try:
        return raw.decode('utf-8').replace('\r\n', '\n').replace('\r', '\n')
    except UnicodeDecodeError as error:
        raise ValueError(f'{path}: {error}') from error


def path_records(root, paths):
    return batch_records((path, read_source(root, path)) for path in paths)


@lru_cache(maxsize=32)
def records(source):
    (_, result), = batch_records((('<source>', source),))
    return result
