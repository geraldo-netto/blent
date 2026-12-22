package com.blent

/** T2856: the host invites at most 30 FPS unless calibration evidence for this
 * tablet, lens and size allows more. Lens, stream and encoder admission still refuse. */
internal object CameraRates { val INVITED = 5..60 }

internal enum class CameraLens(val wire: Int, val label: String) { FRONT(0, "Front"), REAR(1, "Rear") }

internal data class CameraEndpoint(val token: String, val port: Int, val width: Int, val height: Int, val fps: Int, val bitrate: Int,
    val requestedLens: CameraLens? = null, val background: Boolean = false, val freshnessMs: Int = 150,
    val adaptiveBitrate: Boolean = true, val minBitrate: Int = 1000) {
    fun valid(): Boolean = CameraCredential.valid(token) && port in 1..65535 && validProfile() && validFreshness()

    private fun validFreshness() = freshnessMs in 50..2000 && minBitrate in 256..20000

    private fun validProfile(): Boolean = CameraSize(width, height).valid() && fps in CameraRates.INVITED && bitrate in 256..20000

}
