"""Freeze the current conversion sources and record the exact build inputs."""
import hashlib


def copy_sources(root, folder):
    domain = root / 'host/evdi'
    sources = {}
    for path in sorted([domain/'conversion.c', domain/'frame_exchange.c', *domain.glob('*.h')]):
        data = path.read_bytes()
        (folder / path.name).write_bytes(data)
        sources[str(path.relative_to(root))] = hashlib.sha256(data).hexdigest()
    return sources
