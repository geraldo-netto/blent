package com.blent

import android.util.Log
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import org.json.JSONObject

/** Host input, decoder format and mode observations. Effects run under the
 * control session's shared input monitor. */
internal class ControlGreeting(private val input: ControlInputState, private val enqueue: (JSONObject) -> Boolean) {
    private val calibration = MutableStateFlow(false)
    val calibrating = calibration.asStateFlow()
    private var formatReceived = false
    var streamFormat: DecoderFormat? = null
        private set

    /** Graphics-tablet mode uses the host's own screen, so no video will arrive. */
    @Volatile var isPenOnly = false
        private set
    var onModeKnown: ((Boolean) -> Unit)? = null
    var onStreamFormat: ((DecoderFormat?) -> Unit)? = null

    fun resetInput() {
        calibration.value = false
        input.setDirectInput(null)
    }

    fun resetFormat() {
        streamFormat = null
        formatReceived = false
    }

    fun applyInput(message: JSONObject) {
        if (message.has("direct_input")) {
            applyDirect(message)
            return
        }
        if (message.has("touch")) input.setTouchEnabled(message.getBoolean("touch"))
        if (message.has("pen")) input.setPenEnabled(message.getBoolean("pen"))
    }

    private fun applyDirect(message: JSONObject) {
        val direct = message.optJSONObject("direct_input")
        input.setDirectInput(direct)
        if (message.optString("status") == "connected" && direct?.optInt("protocol") == 1) {
            val command = JSONObject().put("type", "negotiate").put("version", 1)
            enqueue(JSONObject().put("type", "direct_input").put("command", command))
        }
    }

    fun applyCalibration(message: JSONObject) {
        if (message.has("calibrating")) calibration.value = message.opt("calibrating") == true
    }

    fun applyDecoder(message: JSONObject, fallbackFps: Int) {
        if (formatReceived && listOf("codec", "fps", "video_width", "video_height").none(message::has)) return
        streamFormat = StreamFormat.read(message, streamFormat, fallbackFps)
        formatReceived = true
        onStreamFormat?.invoke(streamFormat)
    }

    fun applyMode(message: JSONObject) {
        if (!message.has("pen_only")) return
        val pen = message.getBoolean("pen_only")
        if (pen != isPenOnly) {
            isPenOnly = pen
            Log.i(CONTROL_LOG_TAG, "Host mode: ${if (pen) "pen-only" else "display"}")
        }
        onModeKnown?.invoke(pen)
    }
}
