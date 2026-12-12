package com.blent

import android.util.Log
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import org.json.JSONObject

internal data class RejectedStreamSettings(val reason: String, val bitrate: Int, val fps: Int, val requestSnapshot: ControlNotice, val overrides: StreamOverrides)

/** Retained edits survive reconnects. Each rejected field applies only to its current submitted value. Methods that change either lifetime run under the input monitor. */
internal class ControlSettings(
    initialGeneration: Long,
    private val connectionSnapshot: () -> ControlNotice,
    private val enqueue: (JSONObject) -> Boolean,
) {
    private val epoch = ControlEpoch(initialGeneration)
    private val observation = MutableStateFlow<HostSettingsObservation?>(null)
    val hostSettings = observation.asStateFlow()
    private var retained = StreamOverrides()
    private var bitrateSubmission: StreamOverrides? = null
    private var fpsSubmission: StreamOverrides? = null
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
    fun send(change: StreamOverrides): StreamOverrides? {
        if (change.empty) return retained
        if (!epoch.acquire()) {
            clearIntent()
            Log.w(CONTROL_LOG_TAG, "Settings request capacity reached; reopen Blent to change stream settings")
            return null
        }
        retained = retained.merge(change)
        submit(change)
        return retained
    }

    fun clear() {
        epoch.revoke()
        clearIntent()
    }

    private fun clearIntent() {
        retained = StreamOverrides()
        bitrateSubmission = null
        fpsSubmission = null
    }

    fun resend(): Boolean {
        if (retained.empty) return true
        return submit(retained)
    }

    private fun submit(change: StreamOverrides): Boolean {
        if (change.bitrateKbps != null) bitrateSubmission = change
        if (change.fps != null) fpsSubmission = change
        return enqueue(StreamOverridesJson.config(change))
    }

    private fun matching(request: StreamOverrides) = StreamOverrides(
        retained.bitrateKbps?.takeIf { bitrateSubmission == request },
        retained.fps?.takeIf { fpsSubmission == request },
    )

    fun reject(message: JSONObject) {
        val current = HostStreamSettingsJson.read(message) ?: return
        when (message.optString("operation")) {
            "config" -> {
                val requested = message.optJSONObject("requested") ?: return
                val fields = StreamOverridesJson.read(requested) ?: return
                val matching = matching(fields).takeUnless { it.empty } ?: return
                retained = retained.merge(matching.confirmed(current))
            }
            "mode", "resolution" -> Unit
            else -> return
        }
        observe(message)
        onRejected?.invoke(RejectedStreamSettings(
            message.optString("error", "Unsupported stream settings"), retained.bitrateKbps ?: current.bitrateKbps,
            retained.fps ?: current.fps, epoch.snapshot(), retained))
    }
}
