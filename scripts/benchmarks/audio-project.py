#!/usr/bin/env python3
"""Build isolated audio CPU/ART probe from exact sources, using cached dependencies."""
import argparse
import hashlib
from pathlib import Path
import re
import shutil
import android_project as builder

ROOT = Path(__file__).resolve().parents[2]


def require_anchor(source, anchor, name):
    if anchor not in source:
        raise ValueError(f"{name}: current audio contract missing {anchor!r}")


def direct_packets(directory):
    packets = (directory / 'originals/AudioPackets.kt').read_text()
    edits = {'internal class AudioPackets(': 'internal class DirectAudioPackets(',
             'source.readFully(payload)': 'val samples = ShortArray(480 * direction) { source.readShortLe() }',
             'AudioBlock(decodeSamples(),': 'AudioBlock(samples,'}
    for anchor, replacement in edits.items():
        if packets.count(anchor) != 1:
            raise ValueError(f"AudioPackets.kt: missing or ambiguous {anchor!r}")
        packets = packets.replace(anchor, replacement)
    for name in ['payload', 'pcm', 'decodeSamples']:
        pattern = rf'^    private (?:val|fun) {name}\b.*(?:^    }}\n)?'
        if name == 'decodeSamples':
            pattern = rf'^    private fun {name}\b[^\n]*\n(?:^        [^\n]*\n)*^    }}\n'
        packets, count = re.subn(pattern, '', packets, flags=re.M)
        if count != 1:
            raise ValueError(f"AudioPackets.kt: missing or ambiguous {name}")
    for record in ['AudioBlock', 'PlaybackChunk']:
        packets, count = re.subn(rf'^internal data class {record}\(.*\)\n', '', packets, flags=re.M)
        if count != 1:
            raise ValueError(f"AudioPackets.kt: missing or ambiguous {record}")
    (directory / 'app/src/main/java/DirectAudioPackets.kt').write_text(packets)
    (directory / 'originals/DirectAudioPackets.kt').write_text(packets)


def add_pipeline(directory):
    output = (directory / 'originals/AudioOutput.kt').read_text()
    require_anchor(output, 'fun write(samples: ShortArray', 'AudioOutput.kt')
    require_anchor(output, 'suspend fun awaitReady()', 'AudioOutput.kt')
    prefs = (directory / 'originals/AudioPreferences.kt').read_text()
    require_anchor(prefs, 'val speakerLowLatency: Boolean', 'AudioPreferences.kt')
    sources = ROOT / 'scripts/benchmarks/android-audio'
    for name in ['PipelineTrack.kt', 'AudioPipelineProbe.kt', 'AudioModeProbe.kt']:
        shutil.copy2(sources / name, directory / 'app/src/main/java' / name)
    shutil.copy2(sources / 'PipelineTrack.kt', directory / 'originals/PipelineTrack.kt')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--directory', type=Path, required=True)
    parser.add_argument('--package', choices=['com.blent.audiobench.baseline', 'com.blent.audiobench.candidate'], required=True)
    parser.add_argument('--revision')
    args = parser.parse_args()
    args.revision = builder.resolve_revision(args.revision)
    directory = builder.prepare(args.directory, args.package, args.revision)
    sdk_config = ROOT / 'android/local.properties'
    if sdk_config.exists():
        shutil.copy2(sdk_config, directory / 'local.properties')
    builder.add_sources(directory, ['AudioBufferBudget.kt', 'AudioPlaybackQueue.kt', 'AudioClock.kt', 'AudioPackets.kt',
                                    'AudioOutput.kt', 'AudioRoute.kt', 'AudioSpeaker.kt', 'AudioPreferences.kt',
                                    'AudioEndpoint.kt'], args.revision)
    direct_packets(directory)
    add_pipeline(directory)
    receiver = builder.add_receiver(directory, 'AudioQueueReceiver.kt', 'com.blent.benchmark')
    build = directory / 'app/build.gradle.kts'
    build.write_text(build.read_text() + '\ndependencies { implementation("com.squareup.okhttp3:okhttp:4.12.0") }\n')
    builder.assemble(directory, offline=True, no_daemon=True)
    # Reuse provenance hashing, naming the actual benchmark source explicitly.
    result = dict(revision=args.revision or 'working-tree', package=args.package, offline=True,
        benchmark_sha256=hashlib.sha256(receiver.read_bytes()).hexdigest(),
        receiver_base_sha256=hashlib.sha256(builder.receiver_base_path(directory, 'com.blent.benchmark').read_bytes()).hexdigest(),
        mode_sha256=hashlib.sha256((ROOT / "scripts/benchmarks/android-audio/AudioModeProbe.kt").read_bytes()).hexdigest(),
        pipeline_sha256=hashlib.sha256((ROOT / "scripts/benchmarks/android-audio/AudioPipelineProbe.kt").read_bytes()).hexdigest(),
        sources={p.name: hashlib.sha256(p.read_bytes()).hexdigest() for p in (directory / 'originals').glob('*.kt')})
    apk = builder.provenance(directory, 'audio-provenance.json', result)
    print(apk)


if __name__ == '__main__':
    main()
