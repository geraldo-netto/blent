package com.blent

import android.graphics.SurfaceTexture
import android.hardware.camera2.CameraCharacteristics
import android.hardware.camera2.params.StreamConfigurationMap
import android.media.MediaCodec
import android.media.MediaCodecInfo
import android.media.MediaCodecList
import android.media.MediaFormat
import android.os.Build
import android.os.Handler
import android.util.Size
import android.view.Surface
import com.blent.camera.CameraScale

internal data class CameraCapturePlan(val geometry: CameraGeometry, val codec: String)

internal object CameraCaptureSizes {
    private const val MIME = "video/avc"

    fun select(metadata: CameraCharacteristics, endpoint: CameraEndpoint): CameraCapturePlan {
        require(endpoint.fps in CameraRates.INVITED)
        val output = CameraSize(endpoint.width, endpoint.height)
        val map = requireNotNull(metadata.get(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP))
        val direct = sizes(map, MediaCodec::class.java, endpoint.fps)
        val textures = sizes(map, SurfaceTexture::class.java, endpoint.fps)
        val format = encoderFormat(endpoint)
        val codecs = MediaCodecList(MediaCodecList.REGULAR_CODECS).codecInfos.filter { accepts(it, format) }
        check(codecs.isNotEmpty()) { "No qualified AVC encoder for ${output.width}x${output.height} at ${endpoint.fps} FPS" }
        for (codec in codecs) {
            val hardware = Build.VERSION.SDK_INT >= 29 && codec.isHardwareAccelerated
            val geometry = CameraGeometry.select(output, endpoint.fps, direct, textures, true, hardware)
            if (geometry != null) return CameraCapturePlan(geometry, codec.name)
        }
        throw IllegalArgumentException(
            "Camera does not advertise ${output.width}x${output.height} at ${endpoint.fps} FPS, and no qualified scaled path is available")
    }

    private fun accepts(codec: MediaCodecInfo, format: MediaFormat): Boolean {
        if (!codec.isEncoder) return false
        val type = codec.supportedTypes.firstOrNull { it.equals(MIME, ignoreCase = true) } ?: return false
        val caps = codec.getCapabilitiesForType(type)
        return MediaCodecInfo.CodecCapabilities.COLOR_FormatSurface in caps.colorFormats &&
            caps.isFormatSupported(format)
    }

    fun encoderFormat(endpoint: CameraEndpoint): MediaFormat =
        MediaFormat.createVideoFormat(MIME, endpoint.width, endpoint.height).apply {
            setInteger(MediaFormat.KEY_COLOR_FORMAT, MediaCodecInfo.CodecCapabilities.COLOR_FormatSurface)
            setInteger(MediaFormat.KEY_BIT_RATE, endpoint.bitrate * 1000)
            setInteger(MediaFormat.KEY_FRAME_RATE, endpoint.fps)
            setInteger(MediaFormat.KEY_I_FRAME_INTERVAL, 1)
            setInteger(MediaFormat.KEY_PROFILE, MediaCodecInfo.CodecProfileLevel.AVCProfileBaseline)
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
