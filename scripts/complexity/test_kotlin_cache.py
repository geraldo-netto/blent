"""Kotlin analyzer JARs publish only after a complete private compilation."""
from concurrent.futures import ThreadPoolExecutor
import hashlib
import os
from pathlib import Path
import subprocess
import tempfile
from threading import Event
import unittest
import zlib
from unittest.mock import patch
from zipfile import ZipFile

import kotlin


class KotlinAnalyzerCacheTest(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.cache = Path(temporary.name) / 'cache'
        self.cache.mkdir()
        self.source = Path(temporary.name) / 'Metrics.kt'
        self.source.write_text('fun main() {}')
        key = hashlib.sha256(self.source.read_bytes()).hexdigest()
        self.jar = self.cache / f'metrics-{key}.jar'

    def run_tool(self):
        return kotlin.run_tool(self.cache, 'compiler-input.jar', [self.source], 'metrics', 'MetricsKt', [])

    @staticmethod
    def compiler_destination(args):
        return Path(args[args.index('-d') + 1])

    @staticmethod
    def write_archive(destination):
        with ZipFile(destination, 'w') as archive:
            archive.writestr('MetricsKt.class', b'fixture bytecode')

    def run_analyzer(self, args, **_):
        with ZipFile(Path(args[3].split(os.pathsep)[0])) as archive:
            self.assertEqual(archive.read('MetricsKt.class'), b'fixture bytecode')
        return 'fixture\n'

    def test_t2420_concurrent_callers_never_see_a_partial_compilation(self):
        writing = Event()
        finish = Event()

        def compile_archive(args, **_):
            destination = self.compiler_destination(args)
            destination.write_bytes(b'partial compilation')
            writing.set()
            finish.wait()
            self.write_archive(destination)

        with patch.object(kotlin.subprocess, 'run', side_effect=compile_archive), \
                patch.object(kotlin.subprocess, 'check_output', side_effect=self.run_analyzer), ThreadPoolExecutor() as threads:
            first = threads.submit(self.run_tool)
            try:
                self.assertTrue(writing.wait(timeout=2))
                second = threads.submit(self.run_tool)
                published_while_writing = self.jar.exists()
            finally:
                finish.set()
            self.assertFalse(published_while_writing)
            self.assertEqual(first.result(), ['fixture'])
            self.assertEqual(second.result(), ['fixture'])
        self.assertEqual(list(self.cache.iterdir()), [self.jar])

    def test_t2420_failed_compilation_leaves_no_published_jar_and_can_retry(self):
        def fail_partial(args, **_):
            self.compiler_destination(args).write_bytes(b'partial compilation')
            raise subprocess.CalledProcessError(1, args)

        with patch.object(kotlin.subprocess, 'run', side_effect=fail_partial), \
                patch.object(kotlin.subprocess, 'check_output') as analyzer:
            with self.assertRaises(subprocess.CalledProcessError):
                self.run_tool()
            analyzer.assert_not_called()
        self.assertEqual(list(self.cache.iterdir()), [])
        self.assert_retry_builds_one_complete_archive()

    def test_t2420_success_without_a_complete_archive_is_rejected(self):
        def write_partial(args, **_):
            self.compiler_destination(args).write_bytes(b'partial compilation')

        with patch.object(kotlin.subprocess, 'run', side_effect=write_partial), \
                patch.object(kotlin.subprocess, 'check_output') as analyzer:
            with self.assertRaisesRegex(RuntimeError, 'complete analyzer JAR'):
                self.run_tool()
            analyzer.assert_not_called()
        self.assertEqual(list(self.cache.iterdir()), [])

    def test_t2420_truncated_cached_archive_is_rebuilt(self):
        self.jar.write_bytes(b'partial compilation')
        self.assert_retry_builds_one_complete_archive()

    def test_t2420_cached_decompression_error_is_rebuilt(self):
        self.write_archive(self.jar)
        corrupt = zlib.error('invalid compressed data in the cached analyzer')
        with patch.object(ZipFile, 'testzip', side_effect=[corrupt, None, None]):
            self.assert_retry_builds_one_complete_archive()

    def assert_retry_builds_one_complete_archive(self):
        def compile_archive(args, **_):
            self.write_archive(self.compiler_destination(args))

        with patch.object(kotlin.subprocess, 'run', side_effect=compile_archive) as compiler, \
                patch.object(kotlin.subprocess, 'check_output', side_effect=self.run_analyzer):
            self.assertEqual(self.run_tool(), ['fixture'])
            self.assertEqual(self.run_tool(), ['fixture'])
            compiler.assert_called_once()
        self.assertEqual(list(self.cache.iterdir()), [self.jar])
