package com.blent

import android.view.Display
import org.json.JSONArray
import org.json.JSONObject

internal data class PanelPixels(val width: Int, val height: Int) {
    fun json() = JSONObject().put("width", width).put("height", height)

    companion object {
        const val MAX_AXIS = 16384

        fun read(value: Any?): PanelPixels? {
            val obj = value as? JSONObject ?: return null
            val width = obj.opt("width") as? Int ?: return null
            val height = obj.opt("height") as? Int ?: return null
            return checked(width, height)
        }

        fun checked(width: Int, height: Int): PanelPixels? =
            if (width in 1..MAX_AXIS && height in 1..MAX_AXIS) PanelPixels(width, height) else null
    }
}

internal fun Display.Mode.pixels() = PanelPixels.checked(physicalWidth, physicalHeight)

internal data class TabletResolutionRequest(val id: Long, val revision: Long, val resolution: PanelPixels?) {
    companion object {
        fun read(message: JSONObject): TabletResolutionRequest? {
            val id = positiveInteger(message.opt("id")) ?: return null
            val revision = positiveInteger(message.opt("revision")) ?: return null
            val value = message.opt("resolution")
            val resolution = if (value === JSONObject.NULL) null else PanelPixels.read(value) ?: return null
            return TabletResolutionRequest(id, revision, resolution)
        }

        private fun positiveInteger(value: Any?): Long? = when (value) {
            is Int -> value.toLong().takeIf { it > 0 }
            is Long -> value.takeIf { it > 0 }
            else -> null
        }
    }
}

internal data class TabletResolutionLink(val owner: Any, val request: TabletResolutionRequest? = null)

internal data class PanelInventory(val current: PanelPixels, val alternatives: List<PanelPixels>) {
    companion object {
        fun read(display: Display): PanelInventory? {
            val current = display.mode.pixels() ?: return null
            val choices = display.supportedModes.mapNotNull { it.pixels() }.distinct()
                .sortedWith(compareBy(PanelPixels::width, PanelPixels::height)).take(32)
            return PanelInventory(current, choices)
        }
    }
}

/** Main-thread state for one foreground window. Requests and observations are separate. */
internal class TabletResolution(
    private val inventory: () -> PanelInventory?,
    private val apply: (PanelPixels?) -> Boolean,
    private val send: (Any, JSONObject) -> Unit,
) {
    private var owner: Any? = null
    private var foreground = false
    private var observed: PanelInventory? = null
    private var revision = 0L
    private var request: TabletResolutionRequest? = null
    private var selected: PanelPixels? = null
    private var result: String? = null
    private var published: String? = null

    fun link(link: TabletResolutionLink?) {
        if (owner !== link?.owner) {
            owner = link?.owner
            reset()
        }
        observe()
        link?.request?.let(::accept)
    }

    private fun reset() {
        request = null
        if (selected != null) apply(null)
        selected = null
        result = null
        published = null
    }

    fun focus(active: Boolean) {
        if (foreground == active) return
        foreground = active
        revision++
        if (!active && result == "pending") result = "unapplied"
        observe()
    }

    fun observe() {
        val current = inventory()
        if (current != observed) {
            revision++
            observed = current
        }
        if (foreground && selected != null && selected == request?.resolution && selected == current?.current) {
            if (result == "pending" || result == "unapplied") result = "applied"
        }
        publish()
    }

    private fun accept(next: TabletResolutionRequest) {
        if (next.id <= (request?.id ?: 0L)) return
        request = next
        result = "rejected"
        if (admissible(next) && apply(next.resolution)) {
            selected = next.resolution
            result = if (selected == null) "applied" else "pending"
        }
        observe()
    }

    private fun admissible(next: TabletResolutionRequest): Boolean =
        foreground && next.revision == revision && observed?.let {
            next.resolution == null || next.resolution in it.alternatives
        } == true

    fun expire(original: TabletResolutionLink) {
        if (owner !== original.owner || request != original.request || result != "pending") return
        observe()
        if (result == "pending") {
            result = "unapplied"
            publish()
        }
    }

    private fun publish() {
        val target = owner ?: return
        val current = observed ?: return
        val state = JSONObject().put("type", "tablet_resolution_state")
            .put("revision", revision)
            .put("current", current.current.json())
            .put("choices", JSONArray(current.alternatives.map { it.json() }))
            .put("available", foreground)
            .put("selected", selected?.json() ?: JSONObject.NULL)
        request?.let { state.put("id", it.id).put("result", result) }
        val text = state.toString()
        if (text == published) return
        published = text
        send(target, state)
    }
}
