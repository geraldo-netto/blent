package com.blent

import android.graphics.SurfaceTexture
import android.hardware.camera2.CameraCharacteristics
import android.hardware.camera2.params.StreamConfigurationMap
import android.media.MediaCodec
import android.os.Build
import android.os.Handler
import android.util.Size
import android.view.Surface
import com.blent.camera.CameraScale

internal object CameraCaptureSizes {
    fun select(metadata: CameraCharacteristics, endpoint: CameraEndpoint, codec: MediaCodec): CameraGeometry {
        require(endpoint.fps in 5..30)
        val output = CameraSize(endpoint.width, endpoint.height)
        val map = requireNotNull(metadata.get(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP))
        val direct = sizes(map, MediaCodec::class.java, endpoint.fps)
        val encoder = codec.codecInfo
        val caps = encoder.getCapabilitiesForType("video/avc").videoCapabilities
        val accepted = caps.areSizeAndRateSupported(output.width, output.height, endpoint.fps.toDouble())
        val hardware = Build.VERSION.SDK_INT >= 29 && encoder.isHardwareAccelerated
        return requireNotNull(CameraGeometry.select(output, endpoint.fps, direct,
            sizes(map, SurfaceTexture::class.java, endpoint.fps), accepted, hardware)) {
            "Camera or encoder does not advertise ${output.width}x${output.height} at ${endpoint.fps} FPS, and no qualified scaled path is available"
        }
    }

    private fun sizes(map: StreamConfigurationMap, type: Class<*>, fps: Int): Set<CameraSize> {
        // Use the ceiling because a whole frame period is represented in integer nanoseconds.
        val period = (1_000_000_000L + fps - 1) / fps
        return map.getOutputSizes(type).orEmpty()
            .filter { map.getOutputMinFrameDuration(type, it) in 0..period }
            .mapTo(mutableSetOf()) { CameraSize(it.width, it.height) }
    }

    fun scaler(plan: CameraGeometry, surface: Surface, handler: Handler, resources: CameraResources): CameraScale? {
        if (plan.capture == plan.output) return null
        val input = Size(plan.capture.width, plan.capture.height)
        val output = Size(plan.output.width, plan.output.height)
        val scale = CameraScale.openOwned(surface, input, output) { owned ->
            resources.own(owned::close)
        }
        scale.listen(handler)
        return scale
    }
}
