#!/usr/bin/env python3
"""Build isolated audio CPU/ART probe from exact sources, using cached dependencies."""
import argparse
import importlib.util
from pathlib import Path
import re
import shutil
import subprocess

ROOT = Path(__file__).resolve().parents[2]


def require_anchor(source, anchor, name):
    if anchor not in source:
        raise ValueError(f"{name}: current audio contract missing {anchor!r}")


def direct_packets(directory):
    packets = (directory / 'originals/AudioPackets.kt').read_text()
    edits = {'internal class AudioPackets(': 'internal class DirectAudioPackets(',
             'val samples = readSamples(source)': 'val samples = ShortArray(480 * direction) { source.readShortLe() }'}
    for anchor, replacement in edits.items():
        if packets.count(anchor) != 1:
            raise ValueError(f"AudioPackets.kt: missing or ambiguous {anchor!r}")
        packets = packets.replace(anchor, replacement)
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
    if args.revision:
        args.revision = subprocess.check_output(['git', 'rev-parse', '--verify', args.revision + '^{commit}'], cwd=ROOT, text=True).strip()
    spec = importlib.util.spec_from_file_location('capability_project', ROOT / 'scripts/benchmarks/capability-project.py')
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    builder = module.decoder_builder()
    directory = builder.prepare(args)
    sdk_config = ROOT / 'android/local.properties'
    if sdk_config.exists():
        shutil.copy2(sdk_config, directory / 'local.properties')
    for name in ['AudioBufferBudget.kt', 'AudioPlaybackQueue.kt', 'AudioClock.kt', 'AudioPackets.kt', 'AudioOutput.kt', 'AudioRoute.kt', 'AudioSpeaker.kt', 'AudioPreferences.kt', 'AudioEndpoint.kt']:
        source = builder.source(name, args.revision)
        if source is None:
            raise SystemExit('Missing audio source: ' + name)
        (directory / 'originals' / name).write_text(source)
        (directory / 'app/src/main/java' / name).write_text(source)
    direct_packets(directory)
    add_pipeline(directory)
    receiver = ROOT / 'scripts/benchmarks/android-audio/AudioQueueReceiver.kt'
    shutil.copy2(receiver, directory / 'app/src/main/java/AudioQueueReceiver.kt')
    manifest = directory / 'app/src/main/AndroidManifest.xml'
    declaration = ('<receiver android:name="com.blent.benchmark.AudioQueueReceiver" '
                   'android:exported="true" android:permission="android.permission.DUMP" />')
    manifest.write_text(manifest.read_text().replace('</application>', declaration + '</application>'))
    build = directory / 'app/build.gradle.kts'
    build.write_text(build.read_text() + '\ndependencies { implementation("com.squareup.okhttp3:okhttp:4.12.0") }\n')
    subprocess.run([str(ROOT / 'android/gradlew'), '-p', str(directory), '--offline', '--no-daemon', ':app:assembleDebug'], check=True)
    # Reuse provenance hashing, naming the actual benchmark source explicitly.
    import hashlib, json
    apk = directory / 'app/build/outputs/apk/debug/app-debug.apk'
    result = dict(revision=args.revision or 'working-tree', package=args.package, offline=True,
        apk_sha256=hashlib.sha256(apk.read_bytes()).hexdigest(),
        benchmark_sha256=hashlib.sha256(receiver.read_bytes()).hexdigest(),
        mode_sha256=hashlib.sha256((ROOT / "scripts/benchmarks/android-audio/AudioModeProbe.kt").read_bytes()).hexdigest(),
        pipeline_sha256=hashlib.sha256((ROOT / "scripts/benchmarks/android-audio/AudioPipelineProbe.kt").read_bytes()).hexdigest(),
        sources={p.name: hashlib.sha256(p.read_bytes()).hexdigest() for p in (directory / 'originals').glob('*.kt')})
    (directory / 'audio-provenance.json').write_text(json.dumps(result, indent=2) + '\n')
    print(apk)


if __name__ == '__main__':
    main()
