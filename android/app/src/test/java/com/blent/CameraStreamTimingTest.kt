package com.blent

import android.graphics.ImageFormat
import android.hardware.camera2.CameraCharacteristics
import android.hardware.camera2.params.StreamConfigurationMap
import android.util.Size
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.Implementation
import org.robolectric.annotation.Implements
import org.robolectric.shadows.ShadowCameraCharacteristics
import org.robolectric.shadows.ShadowMediaCodecList
import org.robolectric.shadows.StreamConfigurationMapBuilder

@Implements(StreamConfigurationMap::class)
class CameraTimingShadow {
    companion object { var durations: Map<Size, Long> = emptyMap() }

    @Suppress("UNUSED_PARAMETER")
    @Implementation
    fun getOutputMinFrameDuration(type: Class<*>, size: Size) = durations[size] ?: 0L
}

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], shadows = [CameraTimingShadow::class])
class CameraStreamTimingTest {
    private val hd = Size(1280, 720)
    private val full = Size(1920, 1080)

    @Test fun t1914SlowNativeOutputUsesQualifiedScaledInput() {
        CameraTimingShadow.durations = mapOf(full to 66_666_667L, hd to 33_333_334L)
        assertEquals(CameraGeometry(CameraSize(1280, 720), CameraSize(1920, 1080)), plan(30))
        assertEquals(CameraGeometry(CameraSize(1920, 1080), CameraSize(1920, 1080)), plan(15))
    }

    @Test fun t1914BothSlowRejectAndUnknownDurationUsesCameraAeEvidence() {
        CameraTimingShadow.durations = mapOf(full to 66_666_667L, hd to 34_000_000L)
        assertThrows(IllegalArgumentException::class.java) { plan(30) }
        CameraTimingShadow.durations = emptyMap()
        assertEquals(CameraGeometry(CameraSize(1920, 1080), CameraSize(1920, 1080)), plan(30))
    }

    @Test fun t2856_rateAboveThirtyNeedsAdvertisedStreamDurations() {
        CameraTimingShadow.durations = mapOf(full to 33_333_334L, hd to 33_333_334L)
        assertThrows(IllegalArgumentException::class.java) { plan(60) }
        CameraTimingShadow.durations = mapOf(full to 33_333_334L, hd to 16_666_667L)
        assertEquals(CameraGeometry(CameraSize(1280, 720), CameraSize(1920, 1080)), plan(60))
        CameraTimingShadow.durations = mapOf(full to 16_666_667L, hd to 16_666_667L)
        assertEquals(CameraGeometry(CameraSize(1920, 1080), CameraSize(1920, 1080)), plan(60))
        assertThrows(IllegalArgumentException::class.java) { plan(61) }
    }

    private fun plan(fps: Int): CameraGeometry {
        val metadata = ShadowCameraCharacteristics.newCameraCharacteristics()
        val streams = StreamConfigurationMapBuilder.newBuilder()
            .addOutputSize(ImageFormat.PRIVATE, hd).addOutputSize(ImageFormat.PRIVATE, full).build()
        shadowOf(metadata).set(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP, streams)
        ShadowMediaCodecList.reset()
        ShadowMediaCodecList.addCodec(cameraEncoderFixture("fixture.camera.avc", true))
        return try {
            CameraCaptureSizes.select(metadata, CameraEndpoint("a".repeat(64), 12345, 1920, 1080, fps, 3000)).geometry
        } finally { ShadowMediaCodecList.reset() }
    }
}
