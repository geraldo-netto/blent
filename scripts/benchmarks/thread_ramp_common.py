"""T600: shared metadata and ordering for bounded, single-session thread ramps."""
from pathlib import Path
import random
import subprocess
from native_benchmark import host_provenance, shuffled_order, source_hashes

ROOT = Path(__file__).resolve().parents[2]
LEVELS = [1, 2, 4, 8, 12, 16, 24, 32]


def order(repeats=3):
    for repeat in range(repeats):
        for workers in shuffled_order(LEVELS, random.Random(600 + repeat)):
            yield repeat, workers


def metadata(paths):
    return dict(revision=subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=ROOT, text=True).strip(),
                **host_provenance(), sources=source_hashes(paths), levels=LEVELS, ordering='seeded shuffle, seeds 600+repeat')
