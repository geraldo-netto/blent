package com.blent

/** Pixel dimensions on the camera uplink. The export orientation is applied by the receiver. */
internal data class CameraSize(val width: Int, val height: Int) {
    fun valid() = width in 160..1920 && height in 120..1080 && width % 2 == 0 && height % 2 == 0
}

/** A single geometry decision for a capture generation, independent of Camera2 and MediaCodec. */
internal data class CameraGeometry(val capture: CameraSize, val output: CameraSize) {
    companion object {
        private val sd = CameraSize(640, 360)
        private val hd = CameraSize(1280, 720)
        private val fullHd = CameraSize(1920, 1080)
        private val sourceForOutput = mapOf(
            CameraSize(320, 180) to sd,
            CameraSize(800, 450) to sd,
            CameraSize(960, 540) to sd,
            hd to fullHd,
            fullHd to hd,
        )

        fun select(output: CameraSize, fps: Int, direct: Set<CameraSize>, textures: Set<CameraSize>,
                   encoderAccepts: Boolean, hardwareEncoder: Boolean): CameraGeometry? {
            if (!output.valid() || fps !in CameraRates.INVITED || !encoderAccepts) return null
            if (output in direct) return CameraGeometry(output, output)
            val source = sourceForOutput[output] ?: return null
            if (!hardwareEncoder || source !in textures) return null
            return CameraGeometry(source, output)
        }
    }
}
