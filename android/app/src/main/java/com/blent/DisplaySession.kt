package com.blent

import kotlinx.coroutines.flow.StateFlow

internal const val DEFAULT_SMOOTH_VIDEO = true

/** Presentation contract. S is the platform boundary's borrowed display handle;
 * implementations own native execution and never destroy the caller's handle. */
internal interface DisplaySession<S> {
    var routes: DisplayRoutes?
    var token: String?
    var mimeType: String
    var smoothVideo: Boolean
    var streamFps: Int
    var onFrameRendered: ((RenderAcknowledgement) -> Unit)?
    val startupStatus: StateFlow<String?>
    val retirementStatus: StateFlow<String?>
    val decoderDiagnostics: StateFlow<DecoderDiagnostics>
    fun observeConnection(connected: () -> Unit, disconnected: () -> Unit)
    fun setStreamFormat(format: DecoderFormat)
    fun setSurface(surfaceView: S)
    fun onSurfaceDestroyed()
    fun start()
    fun stop()
    fun getFps(): Float
    fun getMbps(): Float
}
