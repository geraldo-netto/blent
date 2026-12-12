"""Publish an AppImage and its corresponding sources under one output lock."""
from contextlib import contextmanager
import fcntl
import gzip
import os
from pathlib import Path
import shutil
import stat
import tarfile
import tempfile


def verify(image, archive):
    if not stat.S_ISREG(image.lstat().st_mode) or not os.access(image, os.X_OK):
        raise ValueError('appimagetool did not produce an executable file')
    with image.open('rb') as binary:
        if binary.read(4) != b'\x7fELF':
            raise ValueError('invalid AppImage executable')
    verify_sources(archive)


def verify_sources(archive):
    # Tar readers stop at the end marker before the gzip checksum. Consume
    # the remaining padding and trailer so a truncated archive cannot qualify.
    with gzip.open(archive, 'rb') as compressed:
        with tarfile.open(fileobj=compressed, mode='r:') as stream:
            first = stream.next()
            if first is None or not first.isdir() or first.name != 'sources':
                raise ValueError('missing corresponding sources')
            while stream.next() is not None:
                pass
        while compressed.read(1024 * 1024):
            pass


def retain(prior, directory):
    directory.mkdir()
    for path in prior:
        try:
            mode = path.lstat().st_mode
        except FileNotFoundError:
            continue
        if not stat.S_ISREG(mode):
            raise ValueError(f'not a regular package output: {path}')
        os.link(path, directory / path.name)


def restore(prior, pending, retired):
    if not pending.exists():
        return
    # Keep every backup intact until restoration is complete. A second
    # interruption leaves the same journal available on the next invocation.
    for path in prior:
        path.unlink(missing_ok=True)
    for path in reversed(prior):
        backup = pending / path.name
        if backup.exists():
            os.link(backup, path)
    pending.rename(retired)


def publish(prior, pending, stage):
    image, archive = prior
    backup = stage / 'backup'
    retain(prior, backup)
    backup.rename(pending)
    try:
        # Never leave a new binary beside the prior source or vice versa.
        image.unlink(missing_ok=True)
        os.replace(stage / archive.name, archive)
        os.replace(stage / image.name, image)
        pending.rename(stage / 'committed')
    except BaseException:
        restore(prior, pending, stage / 'rolled-back')
        raise


@contextmanager
def staging(output, version):
    output.mkdir(parents=True, exist_ok=True)
    prior = (output / f'blent-{version}-x86_64.AppImage',
             output / f'blent-{version}-AppImage-sources.tar.gz')
    pending = output / f'.blent-{version}-appimage.pending'
    # The shared work directory also belongs to this lock. Keep the lock
    # inode in place so competing builders always contend on the same file.
    with (output / '.appimage.lock').open('a') as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        work = output / 'appimage-work'
        if work.exists():
            shutil.rmtree(work)
        work.mkdir()
        # A killed build's files are reclaimed with this workspace. The
        # pending hard links live outside it until recovery succeeds.
        with tempfile.TemporaryDirectory(dir=work, prefix='stage-') as name:
            stage = Path(name)
            restore(prior, pending, stage / 'recovered')
            staged = tuple(stage / path.name for path in prior)
            yield work, *staged
            verify(*staged)
            publish(prior, pending, stage)
