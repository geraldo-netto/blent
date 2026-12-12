"""Shared measurement infrastructure for the isolated native benchmarks."""

import hashlib
import os
import platform
import subprocess


def affinity():
    """Return the CPU identifiers available to this controller."""
    return sorted(os.sched_getaffinity(0))


def host_provenance(affinity_key='affinity'):
    return {'platform': platform.platform(), affinity_key: affinity()}


def compiler_version(compiler):
    """Return the observed compiler banner, including its original newline."""
    return subprocess.check_output([compiler, '--version'], text=True)


def sha256(path):
    """Digest file bytes without holding an entire binary or source in memory."""
    with path.open('rb') as source:
        return hashlib.file_digest(source, 'sha256').hexdigest()


def source_hashes(paths):
    return {str(path): sha256(path) for path in paths}
