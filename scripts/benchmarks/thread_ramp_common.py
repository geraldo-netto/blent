"""T600: shared metadata and ordering for bounded, single-session thread ramps."""
import json
from pathlib import Path
import random
import subprocess
from native_benchmark import host_provenance, source_hashes

ROOT = Path(__file__).resolve().parents[2]
LEVELS = [1, 2, 4, 8, 12, 16, 24, 32]


def save(path, value):
    path.write_text(json.dumps(value, indent=2) + '\n')


def order(repeats=3):
    for repeat in range(repeats):
        levels = LEVELS.copy()
        random.Random(600 + repeat).shuffle(levels)
        for workers in levels:
            yield repeat, workers


def metadata(paths):
    return dict(revision=subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=ROOT, text=True).strip(),
                **host_provenance(), sources=source_hashes(paths), levels=LEVELS, ordering='seeded shuffle, seeds 600+repeat')
