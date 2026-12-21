package com.blent

import android.hardware.display.DisplayManager
import android.os.Handler
import android.os.Looper
import android.view.Display
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.launch

/** Owns the display listener and observation deadline with the foreground Activity. */
internal class ActivityResolutionBinding(
    private val displays: DisplayManager,
    private val scope: CoroutineScope,
    private val control: ControlSession,
    private val window: ActivityWindowPolicy,
    private val reportGeometry: (Display) -> Unit,
) : DisplayManager.DisplayListener {
    private val resolution = TabletResolution({ PanelInventory.read(window.display()) },
        window::selectResolution, control::sendTabletResolution)
    private var observation: Job? = null
    private val rates = MutableStateFlow(currentRates())
    val refreshRates = rates.asStateFlow()

    private fun currentRates() = window.supportedDisplayModes().map { it.refreshRate }

    fun start() {
        if (observation != null) return
        displays.registerDisplayListener(this, Handler(Looper.getMainLooper()))
        rates.value = currentRates()
        observation = scope.launch { control.tabletResolutionLink.collectLatest(::applyLink) }
    }

    private suspend fun applyLink(link: TabletResolutionLink?) {
        control.withTabletResolutionLink(link) { resolution.link(link) }
        if (link?.request == null) return
        delay(2500L)
        control.withTabletResolutionLink(link) { resolution.expire(link) }
    }

    fun stop() {
        val original = observation ?: return
        original.cancel()
        observation = null
        displays.unregisterDisplayListener(this)
        resolution.focus(false)
        resolution.link(null)
    }

    fun focus(active: Boolean) = resolution.focus(active)

    override fun onDisplayChanged(displayId: Int) {
        val display = window.display()
        if (displayId != display.displayId) return
        rates.value = currentRates()
        reportGeometry(display)
        resolution.observe()
    }

    override fun onDisplayAdded(displayId: Int) = onDisplayChanged(displayId)
    override fun onDisplayRemoved(displayId: Int) = onDisplayChanged(displayId)
}
