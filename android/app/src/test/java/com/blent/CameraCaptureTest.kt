package com.blent

import android.content.Context
import android.graphics.ImageFormat
import android.graphics.SurfaceTexture
import android.hardware.camera2.*
import android.media.MediaCodec
import android.media.MediaCodecInfo
import android.media.MediaFormat
import android.os.Handler
import android.os.Looper
import android.util.Range
import android.util.Size
import android.view.Surface
import okio.buffer
import java.net.ServerSocket
import java.nio.ByteBuffer
import java.util.concurrent.*
import kotlinx.coroutines.*
import kotlinx.coroutines.CancellationException
import org.junit.Assert.*
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.*
import org.robolectric.annotation.*
import org.robolectric.shadows.*

internal fun cameraEncoderFixture(name: String, surface: Boolean): MediaCodecInfo {
    val profile = MediaCodecInfo.CodecProfileLevel().apply {
        profile = MediaCodecInfo.CodecProfileLevel.AVCProfileBaseline
        level = MediaCodecInfo.CodecProfileLevel.AVCLevel42
    }
    val color = if (surface) MediaCodecInfo.CodecCapabilities.COLOR_FormatSurface
                else MediaCodecInfo.CodecCapabilities.COLOR_FormatYUV420Flexible
    val caps = MediaCodecInfoBuilder.CodecCapabilitiesBuilder.newBuilder()
        .setMediaFormat(MediaFormat.createVideoFormat("video/avc", 1920, 1080))
        .setIsEncoder(true).setColorFormats(intArrayOf(color)).setProfileLevels(arrayOf(profile)).build()
    return MediaCodecInfoBuilder.newBuilder().setName(name).setIsEncoder(true)
        .setIsHardwareAccelerated(true).setCapabilities(caps).build()
}

@Implements(MediaCodec::class)
class CameraEncoderShadow : ShadowMediaCodec() {
    companion object { val requestedNames = mutableListOf<String>(); var surfaceThread = ""; var step = 0; var releases = 0; var afterPacket: () -> Unit = {}; var frames: List<Triple<Long, Long, Int>> = emptyList(); var nowUs = 0L; var syncRequests = 0; val bitrates = mutableListOf<Int>() }
    @Implementation public override fun __constructor__(name: String, nameIsType: Boolean, encoder: Boolean) {
        requestedNames.add(name)
        super.__constructor__(name, nameIsType, encoder)
    }
    @Implementation fun createInputSurface(): Surface {
        surfaceThread = Thread.currentThread().name
        return Surface(SurfaceTexture(0))
    }
    // T1072: native shadow signature; this fixture does not inspect every platform argument.
    @Suppress("UNUSED_PARAMETER")
    @Implementation fun dequeueOutputBuffer(info: MediaCodec.BufferInfo, timeout: Long): Int {
        if (frames.isNotEmpty() && step in 1..frames.size) {
            val (pts, now, flags) = frames[step++ - 1]
            nowUs = now
            // Negative dequeue results represent polls without a buffer loan.
            if (flags == MediaCodec.INFO_TRY_AGAIN_LATER) return flags
            info.set(1, 3, pts, flags)
            return 0
        }
        return when (step++) {
            0 -> MediaCodec.INFO_OUTPUT_FORMAT_CHANGED
            1 -> { info.set(1, 3, 1000, MediaCodec.BUFFER_FLAG_KEY_FRAME); 0 }
            else -> { info.set(0, 0, 2000, MediaCodec.BUFFER_FLAG_END_OF_STREAM); 0 }
        }
    }
    @Implementation fun setParameters(parameters: android.os.Bundle) {
        if (parameters.containsKey(MediaCodec.PARAMETER_KEY_REQUEST_SYNC_FRAME)) syncRequests++
        if (parameters.containsKey(MediaCodec.PARAMETER_KEY_VIDEO_BITRATE)) bitrates.add(parameters.getInt(MediaCodec.PARAMETER_KEY_VIDEO_BITRATE))
    }
    // T1072: native shadow signature; this fixture does not inspect every platform argument.
    @Suppress("UNUSED_PARAMETER")
    @Implementation fun getOutputBuffer(index: Int): ByteBuffer = ByteBuffer.wrap(byteArrayOf(9, 1, 2, 3, 9))
    @Implementation override fun getOutputFormat(): MediaFormat = MediaFormat().apply {
        setByteBuffer("csd-0", ByteBuffer.wrap(byteArrayOf(0, 0, 1, 0x67)))
    }
    @Implementation override fun releaseOutputBuffer(index: Int, render: Boolean) { releases++; afterPacket() }
}

@Implements(CameraManager::class)
class CameraManagerCaptureShadow {
    companion object { val denial: SecurityException = object : SecurityException("T2744 camera denied") { val marker = Any() }; var failure = 0; var beforeOpen: () -> Unit = {}; var created: CameraDevice? = null }
    private val cameras = mutableMapOf<String, CameraCharacteristics>()
    fun addCamera(id: String, metadata: CameraCharacteristics) { cameras[id] = metadata }
    @Implementation fun getCameraIdList(): Array<String> = cameras.keys.toTypedArray()
    @Implementation fun getCameraCharacteristics(id: String): CameraCharacteristics = cameras.getValue(id)
    // T1072: native shadow signature; this fixture does not inspect every platform argument.
    @Suppress("UNUSED_PARAMETER")
    @Implementation fun openCamera(id: String, callback: CameraDevice.StateCallback, handler: Handler) {
        if (failure == 3) throw denial
        val camera = org.robolectric.shadow.api.Shadow.newInstanceOf(
            Class.forName("android.hardware.camera2.impl.CameraDeviceImpl")) as CameraDevice
        created = camera
        org.robolectric.shadow.api.Shadow.extract<CameraDeviceCaptureShadow>(camera).onClosed = { callback.onClosed(camera) }
        handler.post {
            beforeOpen()
            when (failure) {
                1 -> callback.onDisconnected(camera)
                2 -> callback.onError(camera, CameraDevice.StateCallback.ERROR_CAMERA_IN_USE)
                else -> callback.onOpened(camera)
            }
        }
    }
}

@Implements(className = "android.hardware.camera2.impl.CameraCaptureSessionImpl", isInAndroidSdk = false)
class CameraSessionCaptureShadow {
    var closes = 0
    // T1072: native shadow signature; this fixture does not inspect every platform argument.
    @Suppress("UNUSED_PARAMETER")
    @Implementation fun setRepeatingRequest(request: CaptureRequest, callback: CameraCaptureSession.CaptureCallback?, handler: Handler): Int = 1
    @Implementation fun close() { closes++ }
}

@Implements(className = "android.hardware.camera2.impl.CameraDeviceImpl", isInAndroidSdk = false)
class CameraDeviceCaptureShadow {
    var closes = 0
    var deferClosed = false
    var onClosed: () -> Unit = {}
    val closeRequested = CountDownLatch(1)
    // T1072: native shadow signature; this fixture does not inspect every platform argument.
    @Suppress("UNUSED_PARAMETER")
    @Implementation(maxSdk = 27) fun __constructor__(id: String, callback: CameraDevice.StateCallback, handler: Handler, metadata: CameraCharacteristics, target: Int) {}
    // T1072: native shadow signature; this fixture does not inspect every platform argument.
    @Suppress("UNUSED_PARAMETER")
    @Implementation(minSdk = 28) fun __constructor__(id: String, callback: CameraDevice.StateCallback, executor: Executor, metadata: CameraCharacteristics, physical: Map<String, CameraCharacteristics>, target: Int, context: Context) {}
    @Implementation fun getId(): String = "test"
    companion object { var failSession = false; var beforeSession: () -> Unit = {}; var created: CameraCaptureSession? = null }
    // T1072: native shadow signature; this fixture does not inspect every platform argument.
    @Suppress("UNUSED_PARAMETER")
    @Implementation fun createCaptureSession(surfaces: List<Surface>, callback: CameraCaptureSession.StateCallback, handler: Handler) {
        val session = org.robolectric.shadow.api.Shadow.newInstanceOf(
            Class.forName("android.hardware.camera2.impl.CameraCaptureSessionImpl")) as CameraCaptureSession
        created = session
        handler.post { beforeSession(); if (failSession) callback.onConfigureFailed(session) else callback.onConfigured(session) }
    }
    // T1072: native shadow signature; this fixture does not inspect every platform argument.
    @Suppress("UNUSED_PARAMETER")
    @Implementation fun createCaptureRequest(template: Int): CaptureRequest.Builder {
        val type = Class.forName("android.hardware.camera2.impl.CameraMetadataNative")
        val metadata = org.robolectric.util.ReflectionHelpers.callConstructor(type)
        val arguments = mutableListOf(
            org.robolectric.util.ReflectionHelpers.ClassParameter.from(type, metadata),
            org.robolectric.util.ReflectionHelpers.ClassParameter.from(Boolean::class.javaPrimitiveType, false),
            org.robolectric.util.ReflectionHelpers.ClassParameter.from(Int::class.javaPrimitiveType, -1))
        if (android.os.Build.VERSION.SDK_INT >= 28) {
            arguments.add(org.robolectric.util.ReflectionHelpers.ClassParameter.from(String::class.java, "test"))
            arguments.add(org.robolectric.util.ReflectionHelpers.ClassParameter.from(Set::class.java, null))
        }
        return org.robolectric.util.ReflectionHelpers.callConstructor(CaptureRequest.Builder::class.java, *arguments.toTypedArray())
    }
    @Implementation fun close() {
        closes++
        closeRequested.countDown()
        if (!deferClosed) onClosed()
    }
}

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [27, 34], shadows = [CameraEncoderShadow::class, CameraManagerCaptureShadow::class, CameraDeviceCaptureShadow::class, CameraSessionCaptureShadow::class])
@LooperMode(LooperMode.Mode.PAUSED)
class CameraCaptureTest {
    @Test fun t2757_exactSensorMatchAndClockBasis() {
        val stamps = CameraCadence()
        stamps.record(10001, 12000)
        assertEquals(0, stamps.marker(11, 15000, 13000).size)
        for (invalid in listOf(Long.MIN_VALUE, -1, 0, 15001, Long.MAX_VALUE)) {
            assertEquals(0, stamps.marker(10, 15000, invalid).size)
        }
        val callback = stamps.marker(10, 15000, 13000)
        assertEquals(73, callback.size)
        assertEquals("BlentCameraFrameC00000000000027110000000000000bb800000000000007d0",
            String(callback, 7, 65, Charsets.US_ASCII))
        stamps.realtime = true
        assertTrue(stamps.realtime)
        val sensor = stamps.marker(10, 15000, 13000)
        assertEquals("BlentCameraFrameS0000000000002711000000000000138700000000000007d0",
            String(sensor, 7, 65, Charsets.US_ASCII))
        stamps.record(10002, 13000)
        assertEquals(0, stamps.marker(10, 15000, 13000).size)
    }

    @Test fun t2762_captureStartsAreBoundedDistinctAndExpire() {
        val cadence = CameraCadence()
        val session = org.robolectric.shadow.api.Shadow.newInstanceOf(
            Class.forName("android.hardware.camera2.impl.CameraCaptureSessionImpl")) as CameraCaptureSession
        val request = org.robolectric.shadow.api.Shadow.newInstanceOf(CaptureRequest::class.java)
        cadence.onCaptureStarted(session, request, 1, 0)
        assertEquals(1, cadence.recent(android.os.SystemClock.elapsedRealtimeNanos()))
        val paced = CameraCadence()
        for (i in 0L until 60L) {
            paced.record(i, i * 33_333_333)
            paced.record(i, i * 33_333_333)
        }
        assertEquals(60, paced.recent(1_999_999_999))
        assertEquals(59, paced.recent(2_000_000_000))
        assertEquals(0, paced.recent(4_000_000_000))
        for (i in 60L..400L) paced.record(i, 5_000_000_000)
        assertEquals(255, paced.recent(5_000_000_000))
        assertEquals(0, CameraCadence().recent(5_000_000_000))
    }
    private lateinit var manager: CameraManager
    private lateinit var capture: CameraCapture
    private val deviceCloses get() = CameraManagerCaptureShadow.created?.let {
        org.robolectric.shadow.api.Shadow.extract<CameraDeviceCaptureShadow>(it).closes
    } ?: 0
    private val sessionCloses get() = CameraDeviceCaptureShadow.created?.let {
        org.robolectric.shadow.api.Shadow.extract<CameraSessionCaptureShadow>(it).closes
    } ?: 0

    @Before fun setup() {
        val context = RuntimeEnvironment.getApplication()
        Shadows.shadowOf(context).grantPermissions(android.Manifest.permission.CAMERA)
        manager = context.getSystemService(Context.CAMERA_SERVICE) as CameraManager
        capture = CameraCapture(context)
        CameraEncoderShadow.requestedNames.clear()
        ShadowMediaCodecList.reset()
        ShadowMediaCodecList.addCodec(cameraEncoderFixture("fixture.camera.avc", true))
        CameraEncoderShadow.step = 0; CameraEncoderShadow.releases = 0
        CameraEncoderShadow.afterPacket = {}
        CameraEncoderShadow.frames = emptyList(); CameraEncoderShadow.nowUs = 0; CameraEncoderShadow.syncRequests = 0; CameraEncoderShadow.bitrates.clear()
        CameraManagerCaptureShadow.failure = 0; CameraDeviceCaptureShadow.failSession = false
        CameraManagerCaptureShadow.beforeOpen = {}; CameraDeviceCaptureShadow.beforeSession = {}
        CameraManagerCaptureShadow.created = null; CameraDeviceCaptureShadow.created = null
    }

    private fun addCamera(id: String, facing: Int, size: Size = Size(1280, 720), fps: Int = 30) {
        val metadata = ShadowCameraCharacteristics.newCameraCharacteristics()
        val shadow = Shadows.shadowOf(metadata)
        shadow.set(CameraCharacteristics.LENS_FACING, facing)
        shadow.set(CameraCharacteristics.SENSOR_ORIENTATION, 90)
        shadow.set(CameraCharacteristics.CONTROL_AE_AVAILABLE_TARGET_FPS_RANGES, arrayOf(Range(fps, fps)))
        shadow.set(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP,
            StreamConfigurationMapBuilder.newBuilder().addOutputSize(ImageFormat.PRIVATE, size).build())
        org.robolectric.shadow.api.Shadow.extract<CameraManagerCaptureShadow>(manager).addCamera(id, metadata)
    }

    private fun exercise(lens: CameraLens = CameraLens.REAR, cancelAt: String? = null, failFeedback: Boolean = false,
        size: Size = Size(1280, 720), fps: Int = 30, beforeCapture: () -> Unit = {}): Pair<Throwable?, List<ByteArray>> {
        val executor = Executors.newFixedThreadPool(2)
        try {
            return ServerSocket(0).use { server ->
                val listening = CountDownLatch(1)
                val reader = executor.submit<List<ByteArray>> {
                    listening.countDown()
                    CameraCapturePeer.read(server, failFeedback)
                }
                listening.await()
                beforeCapture()
                val endpoint = CameraEndpoint("a".repeat(64), server.localPort, size.width, size.height, fps, 3000)
                val future = executor.submit<Throwable?> { runCapture(endpoint, lens, cancelAt) }
                idleUntil(future)
                val failure = try { future.get(5, TimeUnit.SECONDS) } finally { server.close() }
                failure to reader.get(5, TimeUnit.SECONDS)
            }
        } finally { executor.shutdownNow() }
    }

    private fun runCapture(endpoint: CameraEndpoint, lens: CameraLens, cancelAt: String?): Throwable? {
        val resources = CameraResources()
        val captureJob = Job()
        when (cancelAt) {
            "open" -> CameraManagerCaptureShadow.beforeOpen = { captureJob.cancel() }
            "session" -> CameraDeviceCaptureShadow.beforeSession = { captureJob.cancel() }
            "packet" -> CameraEncoderShadow.afterPacket = { captureJob.cancel() }
        }
        return runBlocking {
            try {
                withContext(captureJob) { capture.run(endpoint, lens, 1, resources) }
                null
            } catch (error: Exception) { error } finally { resources.close() }
        }
    }

    private fun idleUntil(future: Future<*>) {
        val deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(5)
        while (!future.isDone && System.nanoTime() < deadline) {
            Shadows.shadowOf(Looper.getMainLooper()).idle()
            Thread.sleep(5)
        }
    }

    @Test fun t1863NativeOutputUsesTheOrdinaryCaptureDispatcherEvenWhenScalingIsPossible() {
        val size = Size(800, 450)
        addCamera("rear", CameraCharacteristics.LENS_FACING_BACK, size)
        CameraEncoderShadow.surfaceThread = ""
        assertEquals("Camera encoder stopped", exercise(size = size).first?.message)
        assertTrue(CameraEncoderShadow.surfaceThread.isNotEmpty())
        assertNotEquals("Blent-camera-render", CameraEncoderShadow.surfaceThread.substringBefore(" @"))
    }

    @Test fun t805_codecLeaseEndsBeforeDelayedOrInvalidAcknowledgement() {
        for (ack in listOf(1L, 0L, 2L, Long.MAX_VALUE, null)) {
            CameraEncoderShadow.releases = 0
            val codec = MediaCodec.createEncoderByType("video/avc")
            try {
                val feedback = okio.Buffer().apply { if (ack != null) { writeLong(ack); write(CameraTuningFixture.command) } }
                val source = object : okio.ForwardingSource(feedback) {
                    override fun read(sink: okio.Buffer, byteCount: Long): Long {
                        assertEquals("T805 codec buffer held while awaiting ACK", 1, CameraEncoderShadow.releases)
                        Thread.sleep(10)
                        return super.read(sink, byteCount)
                    }
                }.buffer()
                val output = okio.Buffer()
                val link = CameraLink(CameraPacketOutput(output), source)
                val info = MediaCodec.BufferInfo().apply { set(1, 3, 1000, MediaCodec.BUFFER_FLAG_KEY_FRAME) }
                val result = runCatching { sendOwned(codec, link, info) }
                if (ack == 1L) result.getOrThrow()
                else assertTrue(result.exceptionOrNull().toString(), result.exceptionOrNull() is CameraTransportException)
                assertEquals("T805 lease released twice", 1, CameraEncoderShadow.releases)
                assertEquals(0L, output.readLong()); assertEquals(0, output.readByte().toInt())
                assertEquals(0, output.readByte().toInt()); assertEquals(3, output.readInt())
                assertArrayEquals(byteArrayOf(1, 2, 3), output.readByteArray())
            } finally { codec.release() }
        }
    }

    @Test fun t805_delayedAckSweepRecordsBufferHold() {
        for (delay in listOf(0L, 5L, 20L, 50L, 100L)) {
            repeat(3) {
                CameraEncoderShadow.releases = 0
                var released = 0L
                CameraEncoderShadow.afterPacket = { released = System.nanoTime() }
                val codec = MediaCodec.createEncoderByType("video/avc")
                try {
                    val input = object : okio.ForwardingSource(CameraTuningFixture.ack(1)) {
                        override fun read(sink: okio.Buffer, byteCount: Long): Long {
                            Thread.sleep(delay)
                            return super.read(sink, byteCount)
                        }
                    }.buffer()
                    val output = okio.Buffer()
                    val info = MediaCodec.BufferInfo().apply { set(1, 3, 1000, MediaCodec.BUFFER_FLAG_KEY_FRAME) }
                    val started = System.nanoTime()
                    sendOwned(codec, CameraLink(CameraPacketOutput(output), input, 2000), info)
                    val ended = System.nanoTime()
                    assertEquals(1, CameraEncoderShadow.releases)
                    assertEquals(0L, output.readLong()); assertEquals(0, output.readByte().toInt())
                assertEquals(0, output.readByte().toInt()); assertEquals(3, output.readInt())
                    assertArrayEquals(byteArrayOf(1, 2, 3), output.readByteArray())
                    println("T805 delay_ms=$delay hold_us=${(released - started) / 1000} cycle_us=${(ended - started) / 1000}")
                } finally { codec.release(); CameraEncoderShadow.afterPacket = {} }
            }
        }
    }

    @Test fun t805_failedNativeReleaseIsNeverRetried() {
        val codec = MediaCodec.createEncoderByType("video/avc")
        CameraEncoderShadow.afterPacket = { error("native release failed") }
        try {
            val info = MediaCodec.BufferInfo().apply { set(1, 3, 1000, MediaCodec.BUFFER_FLAG_KEY_FRAME) }
            val failure = runCatching { sendOwned(codec, CameraLink(CameraPacketOutput(okio.Buffer()), CameraTuningFixture.ack(1)), info) }.exceptionOrNull()
            assertEquals("native release failed", failure?.message)
            assertEquals(1, CameraEncoderShadow.releases)
        } finally { CameraEncoderShadow.afterPacket = {}; codec.release() }
    }

    private fun sendOwned(codec: MediaCodec, link: CameraLink, info: MediaCodec.BufferInfo) {
        val method = CameraCapture::class.java.getDeclaredMethod("sendBuffer", MediaCodec::class.java,
            CameraLink::class.java, MediaCodec.BufferInfo::class.java, Int::class.javaPrimitiveType,
            CameraFrameClock::class.java, CameraFreshness::class.java, CameraRate::class.java)
        method.isAccessible = true
        try { method.invoke(capture, codec, link, info, 0, CameraFrameClock(), CameraFreshness(150_000), CameraRate(3000, 1000, true, 150_000)) }
        catch (error: java.lang.reflect.InvocationTargetException) { throw error.targetException }
    }

    @Test fun t618_transportRetryStartsNewConfigurationAndFeedbackSequence() {
        addCamera("rear-id", CameraCharacteristics.LENS_FACING_BACK)
        val (failure, packets) = exercise(failFeedback = true)
        assertEquals("Camera encoder stopped", failure?.message)
        assertEquals(3, packets.size)
        assertArrayEquals(packets[0], packets[1])
        assertEquals(1, sessionCloses)
        assertEquals(1, deviceCloses)
        assertTrue(ShadowLog.getLogsForTag("BlentCamera").any { it.msg.contains("retryBitrateKbps=2250") })
    }

    @Test fun t618_sustainedQueuePressureLowersCodecTarget() {
        capture = CameraCapture(RuntimeEnvironment.getApplication()) { CameraEncoderShadow.nowUs }
        addCamera("rear-id", CameraCharacteristics.LENS_FACING_BACK)
        CameraEncoderShadow.frames = listOf(
            Triple(0L, 0L, MediaCodec.BUFFER_FLAG_KEY_FRAME),
            Triple(33_000L, 1_100_000L, 0),
            Triple(66_000L, 1_200_000L, 0),
            Triple(100_000L, 1_300_000L, 0),
            Triple(1_400_000L, 1_410_000L, MediaCodec.BUFFER_FLAG_KEY_FRAME))
        assertEquals("Camera encoder stopped", exercise().first?.message)
        assertEquals("T618 sustained pressure left bitrate unchanged", listOf(3_000_000, 2_250_000), CameraEncoderShadow.bitrates)
    }

    @Test fun t2414EmptyPollAtDeadlineStopsBeforeAnotherBufferIsBorrowed() {
        expiryAt(MediaCodec.INFO_TRY_AGAIN_LATER, 2)
    }

    @Test fun t2414LateKeyframeIsReleasedOnceWithoutTransmission() {
        expiryAt(MediaCodec.BUFFER_FLAG_KEY_FRAME, 3)
    }

    private fun expiryAt(outcome: Int, expectedReleases: Int) {
        capture = CameraCapture(RuntimeEnvironment.getApplication()) { CameraEncoderShadow.nowUs }
        addCamera("rear-id", CameraCharacteristics.LENS_FACING_BACK)
        CameraEncoderShadow.frames = listOf(
            Triple(0L, 0L, MediaCodec.BUFFER_FLAG_KEY_FRAME),
            Triple(33_000L, 250_000L, 0),
            Triple(0L, 2_249_999L, MediaCodec.INFO_TRY_AGAIN_LATER),
            Triple(2_250_000L, 2_250_000L, outcome))
        val (failure, packets) = exercise()
        assertEquals("Camera encoder did not produce a fresh keyframe", failure?.message)
        assertEquals(2, packets.size)
        assertEquals(1, CameraEncoderShadow.syncRequests)
        assertEquals(5, CameraEncoderShadow.step)
        assertEquals(expectedReleases, CameraEncoderShadow.releases)
        assertEquals(1, deviceCloses)
        assertEquals(1, sessionCloses)
    }

    @Test fun t616_staleGapDiscardsDependentFramesUntilFreshKeyframe() {
        capture = CameraCapture(RuntimeEnvironment.getApplication()) { CameraEncoderShadow.nowUs }
        addCamera("rear-id", CameraCharacteristics.LENS_FACING_BACK)
        CameraEncoderShadow.frames = listOf(
            Triple(0L, 0L, MediaCodec.BUFFER_FLAG_KEY_FRAME),
            Triple(33_000L, 250_000L, 0),
            Triple(66_000L, 260_000L, 0),
            Triple(100_000L, 270_000L, MediaCodec.BUFFER_FLAG_KEY_FRAME),
            Triple(300_000L, 310_000L, MediaCodec.BUFFER_FLAG_KEY_FRAME),
            Triple(333_000L, 340_000L, 0))
        val (failure, packets) = exercise()
        assertEquals("Camera encoder stopped", failure?.message)
        assertEquals("T616 stale/dependent packets reached the wire", 4, packets.size)
        assertEquals(1, CameraEncoderShadow.syncRequests)
        assertEquals(7, CameraEncoderShadow.releases)
    }

    @Test fun t539_nativeAdaptersSendConfigurationAndFramedCameraBytes() {
        addCamera("rear-id", CameraCharacteristics.LENS_FACING_BACK)
        val (failure, packets) = exercise()
        assertEquals("Camera encoder stopped", failure?.message)
        assertEquals(2, packets.size)
        assertArrayEquals(byteArrayOf(0, 0, 1, 0x67), packets[0])
        assertArrayEquals(byteArrayOf(1, 2, 3), packets[1])
        assertEquals(2, CameraEncoderShadow.releases)
    }

    @Test fun t1866PeerAcceptsTheOriginalCaptureAfterSlowStartup() {
        addCamera("slow-rear", CameraCharacteristics.LENS_FACING_BACK)
        val (failure, packets) = exercise(beforeCapture = { Thread.sleep(2200) })
        assertEquals("Camera encoder stopped", failure?.message)
        assertEquals(2, packets.size)
    }

    @Test fun t1932SelectsAndOpensTheFirstQualifiedSurfaceEncoder() {
        addCamera("rear", CameraCharacteristics.LENS_FACING_BACK)
        ShadowMediaCodecList.reset()
        ShadowMediaCodecList.addCodec(cameraEncoderFixture("fixture.unsuitable", false))
        ShadowMediaCodecList.addCodec(cameraEncoderFixture("fixture.usable", true))
        val (failure, packets) = exercise()
        assertEquals("Camera encoder stopped", failure?.message)
        assertEquals(2, packets.size)
        assertEquals(listOf("fixture.usable"), CameraEncoderShadow.requestedNames)
    }

    @Test fun t1932NoQualifiedEncoderDoesNotOpenAnyCodec() {
        addCamera("rear", CameraCharacteristics.LENS_FACING_BACK)
        ShadowMediaCodecList.reset()
        ShadowMediaCodecList.addCodec(cameraEncoderFixture("fixture.unsuitable", false))
        assertTrue(exercise().first?.message.orEmpty().contains("No qualified AVC encoder"))
        assertTrue(CameraEncoderShadow.requestedNames.isEmpty())
    }

    @Test fun t539_frontCameraUsesFacingRatherThanNumericId() {
        addCamera("arbitrary-front", CameraCharacteristics.LENS_FACING_FRONT)
        assertEquals("Camera encoder stopped", exercise(CameraLens.FRONT).first?.message)
    }

    @Test fun t539_unavailableCameraAndUnsupportedSizeFailBeforeOpening() {
        assertEquals("Rear camera unavailable", exercise().first?.message)
        addCamera("rear", CameraCharacteristics.LENS_FACING_BACK, Size(640, 480))
        assertTrue(exercise().first!!.message!!.contains("does not advertise 1280x720"))
    }

    @Test fun t539_unsupportedFrameRateRetiresOpenedResources() {
        addCamera("rear", CameraCharacteristics.LENS_FACING_BACK, fps = 15)
        assertEquals("Camera does not advertise 30 FPS", exercise().first?.message)
    }

    @Test fun t2856_invitedRateAboveTheLensRangesIsRefused() {
        addCamera("rear", CameraCharacteristics.LENS_FACING_BACK, fps = 30)
        assertEquals("Camera does not advertise 60 FPS", exercise(fps = 60).first?.message)
        assertEquals("Camera does not advertise 45 FPS", exercise(fps = 45).first?.message)
    }

    @Test fun t539_cameraOpenAndSessionFailuresStopCapture() {
        addCamera("rear", CameraCharacteristics.LENS_FACING_BACK)
        CameraManagerCaptureShadow.failure = 1
        assertEquals("Camera disconnected", exercise().first?.message)
        CameraManagerCaptureShadow.failure = 2
        assertEquals("Camera error 1", exercise().first?.message)
        CameraManagerCaptureShadow.failure = 0
        CameraDeviceCaptureShadow.failSession = true
        assertEquals("Camera session configuration failed", exercise().first?.message)
    }

    @Test fun t539_cancelledOpenClosesTheLateCameraCallback() {
        addCamera("rear", CameraCharacteristics.LENS_FACING_BACK)
        assertTrue(exercise(cancelAt = "open").first is CancellationException)
        assertEquals(1, deviceCloses)
        assertEquals(0, sessionCloses)
    }

    @Test fun t539_cancelledConfigurationClosesLateSessionAndCamera() {
        addCamera("rear", CameraCharacteristics.LENS_FACING_BACK)
        assertTrue(exercise(cancelAt = "session").first is CancellationException)
        assertEquals(1, sessionCloses)
        assertEquals(1, deviceCloses)
    }

    @Test fun t539_cancelledActiveEncoderReleasesItsCameraAndSession() {
        addCamera("rear", CameraCharacteristics.LENS_FACING_BACK)
        val (failure, packets) = exercise(cancelAt = "packet")
        assertTrue(failure is CancellationException)
        assertEquals(2, packets.size)
        assertEquals(1, sessionCloses)
        assertEquals(1, deviceCloses)
    }
}
