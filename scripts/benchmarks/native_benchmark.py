"""Shared measurement infrastructure for the isolated native benchmarks."""

import hashlib
import json
import os
from pathlib import Path
import platform
import shutil
import subprocess
import tempfile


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


def alternating_order(variants, index, *, forward_on_even):
    """Use opposite traversal on consecutive trials without changing the source order."""
    ordered = list(variants)
    return ordered if (index % 2 == 0) == forward_on_even else ordered[::-1]


def shuffled_order(variants, randomizer):
    """Shuffle a copy using the caller's seeded random stream."""
    ordered = list(variants)
    randomizer.shuffle(ordered)
    return ordered


def persist_report(path, value):
    """Publish a complete JSON snapshot while retaining the last completed one on failure."""
    target = path.resolve()
    with tempfile.TemporaryDirectory(prefix='.benchmark-report-', dir=target.parent) as directory:
        draft = Path(directory) / 'report.json'
        draft.write_text(json.dumps(value, indent=2) + '\n')
        if target.exists():
            shutil.copymode(target, draft)
        draft.replace(target)
