package com.blent

import android.view.MotionEvent
import android.view.SurfaceView
import kotlinx.coroutines.flow.StateFlow
import org.json.JSONObject

/** Owns Android input translation and the shared control monitor. */
internal class TouchCapture(
    private val connected: () -> Boolean,
    send: (JSONObject, Long?) -> Unit,
    sendTouch: (TouchMessage, Long?) -> Unit,
) {
    internal val motion = MotionTranslator(send, sendTouch)
    val directInput: StateFlow<DirectControlsState?> get() = motion.direct.state

    @Synchronized fun selectDirect(mode: String) {
        if (!connected()) return
        motion.direct.select(mode)
        if (motion.direct.state.value?.ready == false) motion.setTouchEnabled(false)
    }
    @Synchronized fun rightClick() { if (connected()) motion.direct.rightClick() }
    @Synchronized fun toggleDrag() { if (connected()) motion.direct.toggleDrag() }
    // The surface only forwards touches to the host; there is no click to perform.
    @android.annotation.SuppressLint("ClickableViewAccessibility")
    fun setSurfaceView(surface: SurfaceView) {
        surface.setOnTouchListener { view, event ->
            handleMotionEvent(event, view.width, view.height)
            true
        }
        surface.setOnHoverListener { view, event ->
            connected() && motion.handleSurfaceHover(event, view.width, view.height)
        }
    }

    fun handleHoverEvent(event: MotionEvent, width: Int, height: Int): Boolean =
        connected() && motion.handleHoverEvent(event, width, height)

    @Synchronized fun handleMotionEvent(event: MotionEvent, width: Int, height: Int): Boolean =
        connected() && motion.handleMotionEvent(event, width, height)
}
