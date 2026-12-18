"""Pinned Kotlin PSI compiler, cached outside the source tree and hash verified."""
import hashlib
import os
from pathlib import Path
import subprocess
import tempfile
import urllib.request
import zlib
from zipfile import BadZipFile, ZipFile

ROOT = Path(__file__).resolve().parent
MAX_ARTIFACT_BYTES = 64 * 1024 * 1024
ARTIFACTS = {
    'org/jetbrains/kotlin/kotlin-compiler-embeddable/1.9.20/kotlin-compiler-embeddable-1.9.20.jar':
        'a25024fe5da8440de01af045c4fcb954a22f078738ec02616085f0cfc57b2702',
    'org/jetbrains/kotlin/kotlin-stdlib/1.9.20/kotlin-stdlib-1.9.20.jar':
        '28a35bcdff46d864f80f346a617e486284b208d17378c41900dfb1de95a90e6c',
    'org/jetbrains/intellij/deps/trove4j/1.0.20200330/trove4j-1.0.20200330.jar':
        'c5fd725bffab51846bf3c77db1383c60aaaebfe1b7fe2f00d23fe1b7df0a439d',
    'org/jetbrains/annotations/13.0/annotations-13.0.jar':
        'ace2a10dc8e2d5fd34925ecac03e4988b2c0f851650c94b8cef49ba1bd111478',
}


def cache_dir():
    base = Path(os.environ.get('XDG_CACHE_HOME') or Path.home() / '.cache')
    result = base / 'blent-complexity'
    result.mkdir(parents=True, exist_ok=True)
    return result


def artifact(cache, coordinate, digest):
    path = cache / coordinate.rsplit('/', 1)[-1]
    if path.exists():
        with path.open('rb') as cached:
            if artifact_digest(cached) != digest:
                raise ValueError(f'Kotlin cache checksum mismatch: {path}')
    else:
        fetch_artifact(cache, coordinate, digest, path)
    return str(path)


def fetch_artifact(cache, coordinate, digest, path):
    temporary_path = None
    try:
        with tempfile.NamedTemporaryFile(dir=cache, delete=False) as temporary:
            temporary_path = Path(temporary.name)
            with urllib.request.urlopen('https://repo.maven.apache.org/maven2/' + coordinate, timeout=60) as response:
                if artifact_digest(response, temporary) != digest:
                    raise ValueError(f'Kotlin dependency checksum mismatch: {coordinate}')
        temporary_path.replace(path)
    finally:
        if temporary_path is not None:
            temporary_path.unlink(missing_ok=True)


def artifact_digest(source, copy_to=None):
    digest = hashlib.sha256()
    size = 0
    while block := source.read(65536):
        size += len(block)
        if size > MAX_ARTIFACT_BYTES:
            raise ValueError('Kotlin dependency exceeds byte limit')
        digest.update(block)
        if copy_to is not None:
            copy_to.write(block)
    return digest.hexdigest()


def complete_analyzer(jar, main_class):
    try:
        with ZipFile(jar) as archive:
            archive.getinfo(main_class.replace('.', '/') + '.class')
            return archive.testzip() is None
    except (FileNotFoundError, BadZipFile, KeyError, zlib.error):
        return False


def compile_analyzer(jar, classpath, sources, main_class):
    # Concurrent compilers own separate output directories beneath the cache.
    with tempfile.TemporaryDirectory(prefix='.compile-', dir=jar.parent) as directory:
        candidate = Path(directory) / jar.name
        subprocess.run(['java', '-cp', classpath, 'org.jetbrains.kotlin.cli.jvm.K2JVMCompiler',
                        '-no-stdlib', '-no-reflect', '-cp', classpath, '-d', str(candidate),
                        *map(str, sources)], check=True)
        if not complete_analyzer(candidate, main_class):
            raise RuntimeError(f'Kotlin compiler did not produce a complete analyzer JAR: {main_class}')
        candidate.replace(jar)


def run_tool(cache, classpath, sources, jar_name, main_class, paths):
    digest = hashlib.sha256(b''.join(source.read_bytes() for source in sources)).hexdigest()
    jar = cache / f'{jar_name}-{digest}.jar'
    if not complete_analyzer(jar, main_class):
        compile_analyzer(jar, classpath, sources, main_class)
    output = subprocess.check_output(['java', '-Djava.awt.headless=true', '-cp',
                                      f'{jar}{os.pathsep}{classpath}', main_class,
                                      *map(str, paths)], text=True)
    return output.splitlines()


def kotlin_scores(paths):
    if not paths:
        return []
    cache = cache_dir()
    classpath = os.pathsep.join(artifact(cache, key, digest) for key, digest in ARTIFACTS.items())
    source = ROOT / 'KotlinMetrics.kt'
    owners = ROOT.parent / 'kotlin/AuthoredKotlin.kt'
    lines = run_tool(cache, classpath, [source, owners], 'metrics', 'KotlinMetricsKt', paths)
    return [parse_result(line) for line in lines]


def parse_result(line):
    path, number, name, score = line.split('\t')
    return path, int(number), name, int(score)
