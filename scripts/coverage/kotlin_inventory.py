"""Use the same pinned Kotlin compiler as the cyclomatic-complexity inventory."""
import os
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'complexity'))
from kotlin import ARTIFACTS, artifact, cache_dir, run_tool
from model import Function, fingerprint


def functions(root, paths):
    if not paths:
        return []
    cache = cache_dir()
    classpath = os.pathsep.join(artifact(cache, key, digest) for key, digest in ARTIFACTS.items())
    source = Path(__file__).with_name('KotlinFunctions.kt')
    owners = Path(__file__).resolve().parents[1] / 'kotlin/AuthoredKotlin.kt'
    lines = run_tool(cache, classpath, [source, owners], 'functions', 'KotlinFunctionsKt', paths)
    return [parse_result(root, line) for line in lines]


def parse_result(root, line):
    path, first, last, name, body = line.split('\t')
    return Function(str(Path(path).resolve().relative_to(root.resolve())), name, int(first), int(last), 'kotlin', body=int(body))
