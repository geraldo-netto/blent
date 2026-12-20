"""T2270: compile the audio probe against the current production contracts."""
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]


class AudioProjectTest(unittest.TestCase):
    def test_t2270_current_probe_builds_and_its_frames_reach_both_readers(self):
        with tempfile.TemporaryDirectory() as temporary:
            project = Path(temporary) / "probe"
            subprocess.run([sys.executable, ROOT / "scripts/benchmarks/audio-project.py",
                            "--directory", project, "--package", "com.blent.audiobench.candidate"],
                           check=True)
            test = project / "app/src/test/java/ProbeFrameTest.kt"
            test.parent.mkdir(parents=True)
            test.write_text("""package com.blent.benchmark
import com.blent.*
import okio.Buffer
import org.junit.Test
class ProbeFrameTest {
    // T2782: both readers must admit a complete frame before comparison.
    @Test fun bothReadersConsumeTwoCompletePackets() {
        val bytes = Buffer()
        val payload = ByteArray(1920) { it.toByte() }
        repeat(2) { AudioPipelineProbe.writeFrame(bytes, it.toLong(), payload) }
        val copy = bytes.clone()
        val current = AudioPackets(7, 2)
        val direct = DirectAudioPackets(7, 2)
        repeat(2) {
            val a = checkNotNull(current.read(bytes) { true })
            val b = checkNotNull(direct.read(copy) { true })
            check(a.samples.contentEquals(b.samples))
            check(a.samples.first() == 256.toShort() && a.samples.last() == 32638.toShort())
            check(a.clock == null && !a.discontinuity)
        }
        check(bytes.exhausted() && copy.exhausted())
    }
}
""")
            with (project / "app/build.gradle.kts").open("a") as script:
                script.write('\ndependencies { testImplementation("junit:junit:4.13.2") }\n')
            subprocess.run([ROOT / "android/gradlew", "-p", project, "--offline",
                            "--no-daemon", ":app:testDebugUnitTest"], check=True)
