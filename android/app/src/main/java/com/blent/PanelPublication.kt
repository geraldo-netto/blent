package com.blent

import org.json.JSONObject

/** Owns panel observations and their publication within one control attempt.
 * The input monitor serializes every operation. */
internal class PanelPublication(private val enqueue: (JSONObject) -> Boolean) {
    private var latest: Resolution? = null
    private var queued: Resolution? = null

    fun remember(width: Int, height: Int, widthMm: Int, heightMm: Int): Boolean {
        if (width <= 0 || height <= 0) return false
        val physicalSizeKnown = widthMm > 0 && heightMm > 0
        latest = Resolution(width, height,
            if (physicalSizeKnown) widthMm else 0,
            if (physicalSizeKnown) heightMm else 0)
        return true
    }

    fun publishPending(): Boolean {
        val observation = latest ?: return true
        if (observation == queued) return true
        if (!enqueue(observation.message())) return false
        queued = observation
        return true
    }

    /** The next attempt publishes its latest observation after authentication. */
    fun resetQueued() { queued = null }

    private data class Resolution(val width: Int, val height: Int, val widthMm: Int, val heightMm: Int) {
        fun message() = JSONObject().apply {
            put("type", "resolution")
            put("width", width)
            put("height", height)
            if (widthMm > 0 && heightMm > 0) {
                put("width_mm", widthMm)
                put("height_mm", heightMm)
            }
        }
    }
}
