"""Snapshot source bytes and publish complete evidence records."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile


def write_json(path, value):
    with tempfile.NamedTemporaryFile(mode='w', dir=path.parent, delete=False) as stream:
        temporary = Path(stream.name)
        try:
            json.dump(value, stream, indent=2)
            stream.write('\n')
        except BaseException:
            stream.close()
            temporary.unlink()
            raise
    try:
        temporary.replace(path)
    finally:
        temporary.unlink(missing_ok=True)


def tracked_paths(root):
    output = subprocess.check_output(
        ['git', 'ls-files', '-z', '--cached', '--others', '--exclude-standard'], cwd=root)
    return sorted(set(Path(os.fsdecode(name)) for name in output.split(b'\0') if name))


def fingerprint(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def snapshot(root, destination):
    destination.mkdir()
    hashes = {}
    for relative in tracked_paths(root):
        source = root / relative
        if source.is_symlink():
            raise ValueError(f'Source symlink requires explicit review: {relative}')
        if not source.exists():
            continue
        target = destination / relative
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(source, target)
        hashes[relative.as_posix()] = fingerprint(target)
    return hashes


def unchanged(root, hashes):
    return all((root / name).resolve() == (root / name).absolute() and (root / name).is_file() and fingerprint(root / name) == value
               for name, value in hashes.items())


def private_unchanged(root, hashes):
    # Cargo artifacts and evidence have dedicated sibling directories. Additional
    # source files could change the meaning of the next candidate in this lane.
    files = {p.relative_to(root).as_posix() for p in root.rglob('*') if not p.is_dir() or p.is_symlink()}
    return files == hashes.keys() and unchanged(root, hashes)


def checkout_matches(root, hashes):
    """T1917: re-enumerate snapshot()'s inventory so added or deleted inputs never match."""
    present = {relative.as_posix() for relative in tracked_paths(root)
               if (root / relative).exists() or (root / relative).is_symlink()}
    return present == hashes.keys() and unchanged(root, hashes)
