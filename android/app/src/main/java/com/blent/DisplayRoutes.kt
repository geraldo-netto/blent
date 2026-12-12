package com.blent

import android.util.Log
import android.view.SurfaceView
/** Immutable local registration snapshot, not remote authority or backend support.
 * Ports are assigned by a local adapter; management messages cannot choose them.
 * Null credentials preserve the existing ADB startup handshake. Credential
 * acceptance remains with token-delivery and private worker IPC boundaries. */
internal data class DisplayRoutes(val revision: Long, val token: String?, val videoPort: Int, val controlPort: Int) {
    init {
        require(revision > 0)
        require(videoPort in 1..65535 && controlPort in 1..65535 && videoPort != controlPort)
    }
    override fun toString() = "DisplayRoutes(revision=$revision, videoPort=$videoPort, controlPort=$controlPort, credential=${token != null})"
}

/** The owner serializes mutations. Readers may borrow an immutable published snapshot. */
internal class DisplayRouteSlot(initial: DisplayRoutes?) {
    @Volatile var current = initial
        private set
    private var revision = initial?.revision ?: 0L

    var token: String?
        get() = current?.token
        set(value) { current = current?.copy(token = value) }

    /** Validate before stopping the owner. Its synchronous transition publishes once, before restart. */
    fun change(next: DisplayRoutes?, transition: (publish: () -> Unit) -> Unit) {
        val original = current
        if (next == original) return
        val originalRevision = revision
        require(next == null || next.revision > originalRevision)
        transition {
            // Stopping the receiver may synchronously select or clear another route.
            if (current === original && revision == originalRevision) {
                current = next
                if (next != null) revision = next.revision
            }
        }
    }
}

/** Optional ADB composition adapter. Calling create is explicit route selection. */
internal object AdbDisplayRoutes {
    private const val VIDEO_PORT = 8890
    private const val CONTROL_PORT = 8891
    val controlUrl get() = "ws://127.0.0.1:$CONTROL_PORT"
    fun create(token: String? = null, revision: Long = 1) = DisplayRoutes(revision, token, VIDEO_PORT, CONTROL_PORT)
}

/** Backend-independent authenticated local destination. Selection never changes
 * camera/audio ownership. The session assigns its own non-repeating revision. */
internal data class DisplayEndpoint(val token: String, val videoPort: Int, val controlPort: Int) {
    init {
        require(token.length == 64 && token.all { it in '0'..'9' || it in 'a'..'f' })
        require(videoPort in 1..65535 && controlPort in 1..65535 && videoPort != controlPort)
    }
    override fun toString() = "DisplayEndpoint(videoPort=$videoPort, controlPort=$controlPort)"
}

internal fun interface DisplayRouteTarget {
    /** Project an already ordered selection without advancing its source cutoff.
     * Null clears external routing and may reconcile a separately admitted fresh
     * ADB credential; observing/replaying a selection grants no new authority. */
    fun selectDisplay(endpoint: DisplayEndpoint?)
}

/** Activity/session-local revisions span backend changes, including ADB return.
 * Invalid destinations and exhaustion cannot wrap or consume a revision. */
internal class DisplayRouteSequence(initial: Long = 1) {
    private var revision = initial
    init { require(initial > 0) }
    fun next(token: String?, videoPort: Int, controlPort: Int): DisplayRoutes {
        check(revision < Long.MAX_VALUE) { "Display route revisions exhausted" }
        return DisplayRoutes(revision + 1, token, videoPort, controlPort).also { revision = it.revision }
    }
}

/** Activity-owned route arbitration. Session endpoints retain their own stop
 * and publication boundaries as the selected route is cleared or replaced. */
internal class DisplayRouteSelector(
    private val prefs: Prefs,
    private val controlSession: () -> TouchCapture?,
    private val displaySession: () -> DisplaySession<SurfaceView>?,
    private val routeSequence: DisplayRouteSequence,
    private val started: () -> Boolean,
    private val connectControl: () -> Unit,
    private val restartVideo: () -> Unit,
    private val resetVideo: () -> Unit,
    private val streamError: (String?) -> Unit,
) : DisplayRouteTarget {
    private val touchCapture get() = controlSession()
    private val videoReceiver get() = displaySession()
    private var externalDisplay = !prefs.adbDeliveryPermitted
    private var externalAvailable = false

    fun clearInitialExternalRoutes() {
        if (externalDisplay) clearRoutes()
    }

    private fun cleanupRoutes() = cleanupAll(
        { touchCapture?.routes = null }, { videoReceiver?.routes = null },
        { touchCapture?.disconnect() }, { videoReceiver?.stop() },
    )

    fun applyToken(restart: Boolean) {
        val token = prefs.hostToken
        if (externalDisplay) { adbAfterExternal(token); return }
        if (token == null) { retireToken(); return }
        val changed = touchCapture?.token != token
        touchCapture?.token = token
        videoReceiver?.token = token
        // Active reconnect loops also captured the previous token. Retire them
        // even when control is temporarily disconnected. Background sessions
        // stay stopped; onStart connects with the updated credentials.
        if (started() && restart && changed) {
            Log.i("Blent", "New session token — reconnecting")
            touchCapture?.disconnect()
            touchCapture?.connect()
            restartVideo()
        }
    }

    override fun selectDisplay(endpoint: DisplayEndpoint?) {
        externalDisplay = true
        externalAvailable = false
        try {
            clearRoutes()
            if (endpoint == null) {
                adbAfterExternal(prefs.hostToken)
                return
            }
            installRoutes(routeSequence.next(endpoint.token, endpoint.videoPort, endpoint.controlPort))
            externalAvailable = true
        } catch (failure: Exception) { routeFailure(failure) }
    }
    private fun clearRoutes() {
        val failures = cleanupRoutes()
        check(failures.isEmpty()) { "Display route cleanup incomplete" }
    }
    private fun installRoutes(routes: DisplayRoutes) {
        touchCapture?.routes = routes
        videoReceiver?.routes = routes
        // Codec and mode come from the new control greeting before video starts.
        resetVideo()
        streamError(null)
        if (started()) connectControl()
    }
    private fun routeFailure(failure: Exception) {
        cleanupRoutes()
        externalAvailable = false
        streamError(failure.message ?: "Display route unavailable")
    }
    private fun adbAfterExternal(token: String?) {
        // Only a protected delivery accepted after the latest USB cutoff can
        // select ADB. Launcher/resume events cannot manufacture this authority.
        if (externalAvailable || !prefs.adbDeliveryPermitted || token == null) return
        try {
            clearRoutes()
            val adb = AdbDisplayRoutes.create(token)
            installRoutes(routeSequence.next(token, adb.videoPort, adb.controlPort))
            externalDisplay = false
        } catch (failure: Exception) { routeFailure(failure) }
    }

    private fun retireToken() {
        // Null at initial ADB startup still permits its token-delivery handshake.
        // Once credentials existed, clearing them must retire their captured work.
        if (touchCapture?.token == null && videoReceiver?.token == null) return
        touchCapture?.disconnect()
        videoReceiver?.stop()
        touchCapture?.token = null
        videoReceiver?.token = null
    }

}
