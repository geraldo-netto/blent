package com.blent

import android.content.Context
import com.blent.camera.CameraScale
import android.hardware.camera2.*
import android.media.MediaCodec
import android.media.MediaCodecInfo
import android.media.MediaFormat
import android.os.Handler
import android.os.Looper
import android.util.Range
import android.view.Surface
import kotlinx.coroutines.*

/** Camera2/MediaCodec resources belong to one foreground, explicitly selected run. */
@OptIn(ExperimentalCoroutinesApi::class)
internal class CameraCapture(context: Context, private val nowUs: () -> Long = { System.nanoTime() / 1000 }) {
    private val manager = context.getSystemService(Context.CAMERA_SERVICE) as CameraManager
    private val handler = Handler(Looper.getMainLooper())

    suspend fun run(endpoint: CameraEndpoint, lens: CameraLens, displayRotation: Int, resources: CameraResources): Nothing = withContext(Dispatchers.IO) {
        val output = CameraSize(endpoint.width, endpoint.height)
        if (CameraGeometry.mayScale(output)) {
            cameraRenderLane { attempts(endpoint, lens, displayRotation, resources) }
        } else attempts(endpoint, lens, displayRotation, resources)
    }

    private suspend fun attempts(endpoint: CameraEndpoint, lens: CameraLens, displayRotation: Int, resources: CameraResources): Nothing {
        val rate = CameraRate(endpoint.bitrate, endpoint.minBitrate, endpoint.adaptiveBitrate, endpoint.freshnessMs * 1000L)
        return CameraRecovery.run(resources) { owned ->
            try { stream(endpoint, lens, displayRotation, owned, rate) }
            catch (error: CameraTransportException) {
                rate.congested(nowUs())
                android.util.Log.i("BlentCamera", "retryBitrateKbps=${rate.current}")
                throw error
            }
        }
    }

    private suspend fun stream(endpoint: CameraEndpoint, lens: CameraLens, displayRotation: Int,
        resources: CameraResources, rate: CameraRate): Nothing {
        val id = cameraId(lens)
        val metadata = manager.getCameraCharacteristics(id)
        val sensor = metadata.get(CameraCharacteristics.SENSOR_ORIENTATION) ?: 0
        val rotation = rotation(sensor, displayRotation, lens)
        android.util.Log.i("BlentCamera", "timestampSource=${metadata.get(CameraCharacteristics.SENSOR_INFO_TIMESTAMP_SOURCE)} age=relative-encoder-queue")
        val tuning = CameraTuning(metadata)
        android.util.Log.i("BlentCamera", "controls=${tuning.capabilities}")
        val codec = MediaCodec.createEncoderByType("video/avc")
        var started = false
        resources.own { try { if (started) codec.stop() } finally { codec.release() } }
        val geometry = CameraCaptureSizes.select(metadata, endpoint, codec)
        android.util.Log.i("BlentCamera", "capture=${geometry.capture.width}x${geometry.capture.height} output=${geometry.output.width}x${geometry.output.height}")
        val sink = CameraWire.connect(endpoint, lens, rotation, resources, tuning.capabilities, geometry)
        configureEncoder(codec, endpoint.copy(bitrate = rate.current))
        val encodedSurface = codec.createInputSurface()
        resources.own { encodedSurface.release() }
        codec.start()
        started = true
        val scaler = CameraCaptureSizes.scaler(geometry, encodedSurface, handler, resources)
        val surface = scaler?.input() ?: encodedSurface
        val camera = withTimeout(5000) { open(id, resources) }
        val session = withTimeout(5000) { session(camera, surface, resources) }
        val fps = frameRate(metadata, endpoint.fps)
        repeat(camera, session, surface, fps, tuning, CameraSensorTuning())
        val live = CameraLiveTuning(tuning.capabilities,
            { values -> repeat(camera, session, surface, fps, tuning, values) },
            { command -> rate.configure(command.bitrate, command.floor, command.adaptive, nowUs()) { target -> updateBitrate(codec, target) }; Unit })
        return drain(codec, sink, endpoint.freshnessMs, rate, resources, live, scaler)
    }

    private fun cameraId(lens: CameraLens): String {
        val facing = if (lens == CameraLens.FRONT) CameraCharacteristics.LENS_FACING_FRONT else CameraCharacteristics.LENS_FACING_BACK
        return manager.cameraIdList.firstOrNull { manager.getCameraCharacteristics(it).get(CameraCharacteristics.LENS_FACING) == facing }
            ?: error("${lens.label} camera unavailable")
    }

    private fun frameRate(metadata: CameraCharacteristics, fps: Int): Range<Int> {
        val ranges = metadata.get(CameraCharacteristics.CONTROL_AE_AVAILABLE_TARGET_FPS_RANGES).orEmpty()
        return ranges.filter { it.contains(fps) }.minByOrNull { it.upper - it.lower }
            ?: error("Camera does not advertise $fps FPS")
    }

    private fun configureEncoder(codec: MediaCodec, endpoint: CameraEndpoint) {
        val format = MediaFormat.createVideoFormat("video/avc", endpoint.width, endpoint.height).apply {
            setInteger(MediaFormat.KEY_COLOR_FORMAT, MediaCodecInfo.CodecCapabilities.COLOR_FormatSurface)
            setInteger(MediaFormat.KEY_BIT_RATE, endpoint.bitrate * 1000)
            setInteger(MediaFormat.KEY_FRAME_RATE, endpoint.fps)
            setInteger(MediaFormat.KEY_I_FRAME_INTERVAL, 1)
            setInteger(MediaFormat.KEY_PROFILE, MediaCodecInfo.CodecProfileLevel.AVCProfileBaseline)
        }
        codec.configure(format, null, null, MediaCodec.CONFIGURE_FLAG_ENCODE)
    }

    @android.annotation.SuppressLint("MissingPermission")
    private suspend fun open(id: String, resources: CameraResources): CameraDevice = suspendCancellableCoroutine { continuation ->
        val startup = CameraDeviceStartup(resources, continuation)
        try { manager.openCamera(id, startup, handler) }
        catch (error: Exception) { startup.abort(error) }
    }

    @Suppress("DEPRECATION")
    private suspend fun session(camera: CameraDevice, surface: Surface, resources: CameraResources): CameraCaptureSession = suspendCancellableCoroutine { continuation ->
        val startup = CameraStartup(resources, continuation, CameraCaptureSession::close)
        try {
            camera.createCaptureSession(listOf(surface), object : CameraCaptureSession.StateCallback() {
                override fun onConfigured(session: CameraCaptureSession) = startup.opened(session)
                override fun onConfigureFailed(session: CameraCaptureSession) = startup.failed(session, "Camera session configuration failed")
            }, handler)
        } catch (error: Exception) { startup.abort(error) }
    }

    private fun repeat(camera: CameraDevice, session: CameraCaptureSession, surface: Surface, fps: Range<Int>, tuning: CameraTuning, values: CameraSensorTuning) {
        val request = camera.createCaptureRequest(CameraDevice.TEMPLATE_RECORD).apply {
            addTarget(surface)
            set(CaptureRequest.CONTROL_AE_TARGET_FPS_RANGE, fps)
            tuning.apply(this, values)
        }.build()
        session.setRepeatingRequest(request, null, handler)
    }

    private suspend fun drain(codec: MediaCodec, sink: CameraLink, freshnessMs: Int, rate: CameraRate, resources: CameraResources, live: CameraLiveTuning, scaler: CameraScale?): Nothing {
        val info = MediaCodec.BufferInfo()
        val clock = CameraFrameClock()
        val freshness = CameraFreshness(freshnessMs * 1000L)
        var progress = android.os.SystemClock.elapsedRealtime()
        while (true) {
            currentCoroutineContext().ensureActive()
            resources.checkActive()
            scaler?.draw()
            val index = codec.dequeueOutputBuffer(info, if (scaler == null) 10_000 else 0)
            when {
                index >= 0 -> { sendBuffer(codec, sink, info, index, clock, freshness, rate); progress = android.os.SystemClock.elapsedRealtime() }
                index == MediaCodec.INFO_OUTPUT_FORMAT_CHANGED -> sendConfiguration(codec.outputFormat, sink)
            }
            sink.takeCommand()?.let { command ->
                resources.checkActive()
                live.accept(command)
                sink.receipt(live)
            }
            check(android.os.SystemClock.elapsedRealtime() - progress < 5000) { "Camera encoder stopped producing frames" }
        }
    }

    private fun sendBuffer(codec: MediaCodec, sink: CameraLink, info: MediaCodec.BufferInfo, index: Int, clock: CameraFrameClock, freshness: CameraFreshness, rate: CameraRate) {
        val lease = CameraBufferLease { codec.releaseOutputBuffer(index, false) }
        try {
            if (info.size > 0) {
                val buffer = requireNotNull(codec.getOutputBuffer(index))
                sendFrame(codec, sink, buffer, info, clock, freshness, rate, lease::close)
            }
            check(info.flags and MediaCodec.BUFFER_FLAG_END_OF_STREAM == 0) { "Camera encoder stopped" }
        } finally { lease.close() }
    }

    private fun sendFrame(codec: MediaCodec, sink: CameraLink, buffer: java.nio.ByteBuffer,
        info: MediaCodec.BufferInfo, clock: CameraFrameClock, freshness: CameraFreshness, rate: CameraRate, copied: () -> Unit) {
        if (info.flags and MediaCodec.BUFFER_FLAG_CODEC_CONFIG != 0) {
            sink.send(buffer, info.offset, info.size, 0, copied)
            return
        }
        val now = nowUs()
        val age = clock.ageUs(info.presentationTimeUs, now)
        val key = info.flags and MediaCodec.BUFFER_FLAG_KEY_FRAME != 0
        val feedback = when (freshness.choose(age, key, now)) {
            CameraFreshness.Decision.SEND -> sink.send(buffer, info.offset, info.size, age, copied)
            CameraFreshness.Decision.DROP -> 0L
            CameraFreshness.Decision.REQUEST_SYNC -> {
                android.util.Log.i("BlentCamera", "freshnessGap dropped=${freshness.dropped} queueAgeUs=$age")
                codec.setParameters(android.os.Bundle().apply { putInt(MediaCodec.PARAMETER_KEY_REQUEST_SYNC_FRAME, 0) })
                0L
            }
        }
        updateBitrate(codec, rate.observe(age + feedback, nowUs()))
    }

    private fun updateBitrate(codec: MediaCodec, bitrate: Int?) {
        if (bitrate == null) return
        codec.setParameters(android.os.Bundle().apply { putInt(MediaCodec.PARAMETER_KEY_VIDEO_BITRATE, bitrate * 1000) })
        android.util.Log.i("BlentCamera", "bitrateKbps=$bitrate")
    }

    private fun sendConfiguration(format: MediaFormat, sink: CameraLink) {
        for (key in listOf("csd-0", "csd-1")) {
            val buffer = format.getByteBuffer(key) ?: continue
            sink.send(buffer, buffer.position(), buffer.remaining(), 0)
        }
    }

    companion object {
        fun rotation(sensor: Int, display: Int, lens: CameraLens): Int {
            val degrees = (display.coerceIn(0, 3) * 90)
            val adjusted = if (lens == CameraLens.FRONT) sensor + degrees else sensor - degrees
            return ((adjusted + 360) % 360) / 90
        }
    }
}
