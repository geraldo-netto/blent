"""Shared builders for disposable Android benchmark projects."""
import hashlib
import json
import re
from pathlib import Path
import shutil
import subprocess

ROOT = Path(__file__).resolve().parents[2]
SOURCE = ROOT / 'android/app/src/main/java/com/blent'
SHARED = ['DecoderSession.kt', 'VideoTiming.kt', 'DecoderOutputWatchdog.kt', 'CodecLifetime.kt', 'NativeDeadline.kt', 'NativeQueryLane.kt', 'GenerationFence.kt',
          'DecoderDiagnostics.kt', 'DecoderInput.kt', 'DecoderInputPacket.kt', 'DecoderCodecAccess.kt', 'DecoderInputAccess.kt', 'CodecInputAccess.kt', 'DecoderConfiguration.kt',
          'VideoPacketReader.kt', 'VideoPresentationClock.kt', 'DecoderOutputPolicy.kt', 'DecoderOutputAndroid.kt', 'VideoCodec.kt',
          'MediaProfiles.kt', 'MediaInventory.kt', 'DecoderSelection.kt', 'JsonNumbers.kt',
          'VideoContract.kt', 'VideoProfiles.kt', 'DecoderCapabilities.kt', 'DecoderEligibility.kt',
          'DecoderSelectionJson.kt', 'DecoderSelectionAndroid.kt']
MANIFEST = '''<manifest xmlns:android="http://schemas.android.com/apk/res/android">
<uses-permission android:name="android.permission.INTERNET" />
<application android:theme="@android:style/Theme.Material.Light.NoActionBar" android:label="Blent decoder replay">
<activity android:name="com.blent.benchmark.MainActivity" android:exported="true"
 android:showWhenLocked="true" android:turnScreenOn="true"
 android:permission="android.permission.DUMP" android:screenOrientation="landscape" />
</application></manifest>
'''
BUILD = '''plugins { id("com.android.application") }
android {
 namespace = "com.blent.benchmark"
 compileSdk = 34
 defaultConfig { applicationId = "PACKAGE"; minSdk = 27; targetSdk = 34; versionCode = 1; versionName = "1" }
 compileOptions { sourceCompatibility = JavaVersion.VERSION_17; targetCompatibility = JavaVersion.VERSION_17 }
}
dependencies { implementation("org.jetbrains.kotlinx:kotlinx-coroutines-android:1.7.3") }
'''
BRIDGE = '''package com.blent.benchmark
import com.blent.*
'''
SOCKET_BRIDGE = '''
internal fun createReplayInput(decoder: DecoderSession, profile: String, active: () -> Boolean): ReplayInput? = when (profile) {
    "socket-heap" -> SocketReplay(decoder, false, active)
    "socket-direct" -> SocketReplay(decoder, true, active)
    else -> null
}
'''
CURRENT_BRIDGE = """
internal fun discardedOutputs(decoder: DecoderSession): Long = decoder.discardedOutputs
internal fun observeReplayCodec(decoder: DecoderSession, observe: (android.media.MediaCodec, String) -> Unit) {
    val create = decoder.createCodec
    decoder.createCodec = { request -> create(request).also { observe(it, request.mimeType) } }
}
internal fun replayFormat(clip: ReplayClip, selection: org.json.JSONObject?): DecoderFormat =
    requestFormat(clip.mime, clip.width, clip.height, clip.fps, selection)
internal fun requestFormat(mime: String, width: Int, height: Int, fps: Int, selection: org.json.JSONObject?): DecoderFormat {
    val base = DecoderFormat(mime, width, height, fps)
    return if (selection == null) base else base.copy(selection = DecoderSelectionJson.read(selection))
}
internal fun replayReceipt(decoder: DecoderSession): String? = decoder.configuredSelectionReceipt
internal fun replayRetirementPending(): Boolean = CodecLifetime.retirementPending()
"""
RECEIVERS = {
    'CapabilityReportReceiver.kt': 'android-capabilities/CapabilityReportReceiver.kt',
    'AudioQueueReceiver.kt': 'android-audio/AudioQueueReceiver.kt',
    'CameraProbeReceiver.kt': 'android-camera/CameraProbeReceiver.kt',
    'WorkerAcceptanceReceiver.kt': 'android-worker-tests/WorkerAcceptanceReceiver.kt',
}


def source(name, revision):
    path = SOURCE / name
    if revision:
        result = subprocess.run(['git', 'show', f'{revision}:{path.relative_to(ROOT)}'], cwd=ROOT, capture_output=True, text=True)
        return result.stdout if result.returncode == 0 else None
    return path.read_text() if path.exists() else None


def add_sources(directory, names, revision=None):
    originals = directory / 'originals'
    app_sources = directory / 'app/src/main/java'
    originals.mkdir(exist_ok=True)
    app_sources.mkdir(parents=True, exist_ok=True)
    copied = {}
    for name in names:
        text = source(name, revision)
        if text is None:
            raise ValueError(f'Current decoder dependency missing: {name}')
        (originals / name).write_text(text)
        (app_sources / name).write_text(text)
        copied[name] = text
    return copied


def shared_sources(directory, revision):
    originals = add_sources(directory, SHARED, revision)
    app_sources = directory / 'app/src/main/java'
    for name, text in originals.items():
        text = instrument_dequeue(name, text, 'Input', 'CodecInputAccess.kt')
        text = instrument_dequeue(name, text, 'Output', 'DecoderSession.kt')
        text = instrument_timing(name, text)
        (app_sources / name).write_text(text)


def instrument_dequeue(name, text, direction, expected_source):
    method = f'dequeue{direction}Buffer'
    pattern = rf'((?:\w+\.)?codec)\.{method}\('
    result, count = re.subn(pattern, rf'BenchMetrics.{direction.lower()}(\1, ', text)
    expected = int(name == expected_source)
    if count != expected:
        raise ValueError(f'{name} {method} hook expected {expected}, found {count}')
    return result


def replace_hook(text, anchor, replacement, description):
    count = text.count(anchor)
    if count != 1:
        raise ValueError(f'{description} hook expected 1, found {count}')
    return text.replace(anchor, replacement)


def instrument_timing(name, text):
    if name == 'VideoTiming.kt':
        return instrument_video_timing(text)
    if name == 'DecoderSession.kt':
        return instrument_decoder_callbacks(text)
    return text


def instrument_video_timing(text):
    signature = 'fun noteReleased(seq: Int, expectedEpoch: Epoch = epoch) {'
    text = replace_hook(text, signature, signature + '\n        BenchMetrics.released(seq)', 'timing release')
    hit = 'if (cached >= 0 && valid[cached] && arrivalSeq[cached] == seq) return cached'
    return replace_hook(text, hit, 'if (cached >= 0 && valid[cached] && arrivalSeq[cached] == seq) { '
                        'BenchMetrics.timingLookup(true); return cached }\n        BenchMetrics.timingLookup(false)',
                        'timing cache')


def instrument_decoder_callbacks(text):
    listener = 'codec.setOnFrameRenderedListener({ _, presentationTimeUs, _ ->'
    text = replace_hook(text, listener, 'codec.setOnFrameRenderedListener({ _, presentationTimeUs, renderedNanos ->\n'
                        '                    BenchMetrics.notified(presentationTimeUs.toInt(), renderedNanos)',
                        'render callback')
    return replace_hook(text, '{ discardedCount.incrementAndGet() }',
                        '{ sequence -> BenchMetrics.discarded(sequence); discardedCount.incrementAndGet() }',
                        'discard callback')


def prepare_project(directory, package, label='Blent decoder replay'):
    directory = Path(directory).resolve()
    directory.mkdir()
    (directory / 'app/src/main/java').mkdir(parents=True)
    for filename in ['build.gradle.kts', 'settings.gradle.kts', 'gradle.properties']:
        shutil.copy2(ROOT / 'android' / filename, directory / filename)
    (directory / 'app/build.gradle.kts').write_text(BUILD.replace('PACKAGE', package))
    (directory / 'app/src/main/AndroidManifest.xml').write_text(MANIFEST.replace('Blent decoder replay', label))
    return directory


def prepare(directory, package, revision=None):
    directory = prepare_project(directory, package)
    shared_sources(directory, revision)
    copy_replay_sources(directory)
    (directory / 'app/src/main/java/ProfileBridge.kt').write_text(BRIDGE + SOCKET_BRIDGE + CURRENT_BRIDGE)
    return directory


def copy_replay_sources(directory):
    production = (directory / 'originals/DecoderSession.kt').read_text()
    if 'fun rendered(receipt: RenderAcknowledgement)' not in production:
        raise ValueError('Current render acknowledgement contract required')
    for path in (ROOT / 'scripts/benchmarks/android-decoder').rglob('*.kt'):
        shutil.copy2(path, directory / 'app/src/main/java' / path.name)


def add_receiver(directory, filename, package):
    if filename not in RECEIVERS:
        raise ValueError(f'Unsupported benchmark receiver: {filename}')
    source_path = Path(__file__).parent / RECEIVERS[filename]
    target = receiver_target(directory, filename, package)
    target.parent.mkdir(parents=True, exist_ok=True)
    shutil.copy2(source_path, target)
    base = Path(__file__).parent / 'android-worker-tests/BenchmarkReceiverBase.kt'
    shutil.copy2(base, receiver_base_path(directory, package))
    add_receiver_declaration(directory, package, filename.removesuffix('.kt'))
    return target


def receiver_target(directory, filename, package):
    target = directory / 'app/src/main/java'
    if package == 'com.blent':
        target /= 'com/blent'
    return target / filename


def receiver_base_path(directory, package):
    target = directory / 'app/src/main/java'
    if package == 'com.blent':
        target /= 'com/blent'
    return target / 'BenchmarkReceiverBase.kt'


def add_receiver_declaration(directory, package, class_name):
    manifest = directory / 'app/src/main/AndroidManifest.xml'
    declaration = (f'<receiver android:name="{package}.{class_name}" android:exported="true" '
                   'android:permission="android.permission.DUMP" />')
    manifest.write_text(manifest.read_text().replace('</application>', declaration + '</application>'))


def assemble(directory, offline=False, no_daemon=False, tasks=(':app:assembleDebug',)):
    command = [str(ROOT / 'android/gradlew'), '-p', str(directory)]
    if offline:
        command.append('--offline')
    if no_daemon:
        command.append('--no-daemon')
    subprocess.run([*command, *tasks], check=True)
    return directory / 'app/build/outputs/apk/debug/app-debug.apk'


def provenance(directory, filename, metadata, apk_path=None):
    apk = apk_path or directory / 'app/build/outputs/apk/debug/app-debug.apk'
    with apk.open('rb') as data:
        metadata['apk_sha256'] = hashlib.file_digest(data, 'sha256').hexdigest()
    write_provenance(directory, filename, metadata)
    return apk


def write_provenance(directory, filename, metadata):
    (directory / filename).write_text(json.dumps(metadata, indent=2) + '\n')


def resolve_revision(revision):
    if not revision:
        return None
    return subprocess.check_output(['git', 'rev-parse', '--verify', revision + '^{commit}'], cwd=ROOT, text=True).strip()
