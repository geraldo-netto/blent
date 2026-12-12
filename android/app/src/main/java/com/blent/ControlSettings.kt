package com.blent

import android.util.Log
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import org.json.JSONObject

internal data class RejectedStreamSettings(val reason: String, val bitrate: Int, val fps: Int, val requestSnapshot: ControlNotice, val overrides: StreamOverrides)

/** Retained edits survive reconnects. A rejection applies only to the last
 * submission. Methods that change either lifetime run under the input monitor. */
internal class ControlSettings(
    initialGeneration: Long,
    private val connectionSnapshot: () -> ControlNotice,
    private val enqueue: (JSONObject) -> Boolean,
) {
    private val epoch = ControlEpoch(initialGeneration)
    private val observation = MutableStateFlow<HostSettingsObservation?>(null)
    val hostSettings = observation.asStateFlow()
    private var retained = StreamOverrides()
    private var submitted: StreamOverrides? = null
    val snapshot get() = epoch.snapshot()
    val fallbackFps get() = retained.fps ?: Prefs.DEFAULT_FPS
    var onRejected: ((RejectedStreamSettings) -> Unit)? = null

    fun current(original: ControlNotice): Boolean = epoch.current(original)

    fun resetObservation() { observation.value = null }

    fun observe(message: JSONObject) {
        if (!message.has("bitrate") && !message.has("fps")) return
        observation.value = HostStreamSettingsJson.read(message)?.let { HostSettingsObservation(it, connectionSnapshot()) }
    }

    /** Send only this edit. Retain the explicit fields for future reconnects. */
    fun send(change: StreamOverrides) {
        if (change.empty) return
        if (!epoch.acquire()) {
            clearIntent()
            Log.w(CONTROL_LOG_TAG, "Settings request capacity reached; reopen Blent to change stream settings")
            return
        }
        retained = retained.merge(change)
        submitted = change
        enqueue(StreamOverridesJson.config(change))
    }

    fun clear() {
        epoch.revoke()
        clearIntent()
    }

    private fun clearIntent() {
        retained = StreamOverrides()
        submitted = null
    }

    fun resend(): Boolean {
        if (retained.empty) return true
        submitted = retained
        return enqueue(StreamOverridesJson.config(retained))
    }

    private fun matches(requested: JSONObject): Boolean {
        val original = submitted ?: return false
        return StreamOverridesJson.read(requested) == original
    }

    fun reject(message: JSONObject) {
        val requested = message.optJSONObject("requested")
        if (requested != null && !matches(requested)) return
        val current = HostStreamSettingsJson.read(message) ?: return
        retained = retained.confirmed(current)
        observe(message)
        onRejected?.invoke(RejectedStreamSettings(
            message.optString("error", "Unsupported stream settings"), current.bitrateKbps,
            current.fps, epoch.snapshot(), retained))
    }
}
