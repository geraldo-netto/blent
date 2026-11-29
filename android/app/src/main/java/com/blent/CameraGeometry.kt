package com.blent

/** Pixel dimensions on the camera uplink. The export orientation is applied by the receiver. */
internal data class CameraSize(val width: Int, val height: Int) {
    fun valid() = width in 160..1920 && height in 120..1080 && width % 2 == 0 && height % 2 == 0
}

/** A single geometry decision for a capture generation, independent of Camera2 and MediaCodec. */
internal data class CameraGeometry(val capture: CameraSize, val output: CameraSize) {
    companion object {
        private val scaledSource = CameraSize(640, 360)
        private val qualifiedOutputs = setOf(CameraSize(320, 180), CameraSize(800, 450), CameraSize(960, 540))

        private fun mayScale(output: CameraSize) = output in qualifiedOutputs

        fun select(output: CameraSize, fps: Int, direct: Set<CameraSize>, textures: Set<CameraSize>,
                   encoderAccepts: Boolean, hardwareEncoder: Boolean): CameraGeometry? {
            if (!output.valid() || fps !in 5..30 || !encoderAccepts) return null
            if (output in direct) return CameraGeometry(output, output)
            if (!hardwareEncoder || !mayScale(output) || scaledSource !in textures) return null
            return CameraGeometry(scaledSource, output)
        }
    }
}
