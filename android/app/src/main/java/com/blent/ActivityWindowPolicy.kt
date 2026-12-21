package com.blent

import android.app.Activity
import android.os.Build
import android.view.View
import android.view.WindowInsetsController
import android.view.WindowManager
import kotlinx.coroutines.flow.Flow
import kotlin.math.abs

/** Activity-window overrides and sensor ownership; never writes system settings. */
internal class ActivityWindowPolicy(private val activity: Activity, private val prefs: Prefs) {
    private val wake = WindowPowerBinding(::keepScreenOn)
    fun start() { started = true; applyOrientation() }
    fun startWake(initial: ScreenWakeDemand, updates: Flow<ScreenWakeDemand>) { wake.start(initial, updates) }
    fun stop() {
        started = false
        cleanupAll(wake::stop, ::stopTiltListener).firstOrNull()?.let { throw it }
    }
    private fun keepScreenOn(enabled: Boolean) {
        val flag = WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON
        if (enabled) activity.window.addFlags(flag) else activity.window.clearFlags(flag)
    }

    /** Window overrides apply only while Blent is foreground. */
    fun applyDisplaySettings() {
        activity.window.attributes = activity.window.attributes.apply { screenBrightness = prefs.brightnessPercent / 100f }
        requestRefreshRate(prefs.displayRefreshRate)
    }

    @Suppress("DEPRECATION")
    fun display(): android.view.Display = activity.windowManager.defaultDisplay

    private var selectedResolution: PanelPixels? = null
    private var refreshOnly = false

    fun supportedDisplayModes(): List<android.view.Display.Mode> {
        val display = display()
        return modesAt(display, display.mode.pixels())
    }

    private fun modesAt(display: android.view.Display, pixels: PanelPixels?) =
        display.supportedModes.filter { pixels != null && it.pixels() == pixels }

    fun selectResolution(resolution: PanelPixels?): Boolean {
        if (resolution == null && selectedResolution != null) {
            // A mode ID at the former size would pin that resolution after clearing it.
            refreshOnly = true
            selectedResolution = null
        }
        if (!requestDisplayMode(prefs.displayRefreshRate, resolution)) return false
        selectedResolution = resolution
        return true
    }

    fun requestRefreshRate(refreshRate: Float) {
        requestDisplayMode(refreshRate, selectedResolution)
    }

    private fun bestMode(refreshRate: Float, resolution: PanelPixels?): android.view.Display.Mode? {
        val display = display()
        if (refreshRate == 0f && resolution == null) return null
        val rate = if (refreshRate == 0f) display.mode.refreshRate else refreshRate
        return modesAt(display, resolution ?: display.mode.pixels()).minByOrNull { abs(it.refreshRate - rate) }
    }

    private fun requestDisplayMode(refreshRate: Float, resolution: PanelPixels?): Boolean = try {
        val best = bestMode(refreshRate, resolution)
        if (resolution != null && best == null) false else {
            val lp = activity.window.attributes
            lp.preferredDisplayModeId = if (refreshOnly && resolution == null) 0 else best?.modeId ?: 0
            lp.preferredRefreshRate = best?.refreshRate ?: 0f
            activity.window.attributes = lp
            android.util.Log.i("Blent", "Requested display mode ${lp.preferredDisplayModeId} @ ${lp.preferredRefreshRate}Hz")
            true
        }
    } catch (e: Exception) {
        android.util.Log.w("Blent", "Could not request a display mode: ${e.message}")
        false
    }

    /**
     * Which way round the tablet is held.
     *
     * The manifest's sensorLandscape ought to flip between the two landscape
     * directions on its own, but on the reference tablet (Tab S9 Ultra, One
     * UI, auto-rotate on) it never left "camera up". So the automatic mode
     * reads the tilt sensor itself and pins the direction explicitly, which
     * the system does honour; the manual modes pin it and ignore the sensor.
     */
    private var tiltListener: android.view.OrientationEventListener? = null
    private var started = false

    fun applyOrientation() {
        when (prefs.orientation) {
            Prefs.ORIENTATION_CAMERA_UP -> {
                stopTiltListener()
                activity.requestedOrientation = android.content.pm.ActivityInfo.SCREEN_ORIENTATION_LANDSCAPE
            }
            Prefs.ORIENTATION_CAMERA_DOWN -> {
                stopTiltListener()
                activity.requestedOrientation = android.content.pm.ActivityInfo.SCREEN_ORIENTATION_REVERSE_LANDSCAPE
            }
            else -> {
                activity.requestedOrientation = android.content.pm.ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE
                if (started) startTiltListener()
            }
        }
    }

    @Suppress("DEPRECATION")
    fun startTiltListener() {
        if (tiltListener != null) return
        val display = activity.windowManager.defaultDisplay
        val size = android.graphics.Point().also { display.getRealSize(it) }
        val naturalLandscape = OrientationPolicy.naturallyLandscape(size.x, size.y, display.rotation)
        val listener = object : android.view.OrientationEventListener(activity) {
            override fun onOrientationChanged(orientation: Int) {
                val want = OrientationPolicy.landscapeForSensor(orientation, naturalLandscape) ?: return
                if (activity.requestedOrientation != want) activity.requestedOrientation = want
            }
        }
        if (!listener.canDetectOrientation()) return
        listener.enable()
        tiltListener = listener
    }

    fun stopTiltListener() {
        tiltListener?.disable()
        tiltListener = null
    }

    fun enableImmersiveMode() {
        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                activity.window.setDecorFitsSystemWindows(false)
                activity.window.insetsController?.let { controller ->
                    controller.hide(
                        android.view.WindowInsets.Type.statusBars() or
                        android.view.WindowInsets.Type.navigationBars()
                    )
                    controller.systemBarsBehavior =
                        WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
                }
            } else {
                @Suppress("DEPRECATION")
                activity.window.decorView.systemUiVisibility = (
                    View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY or
                    View.SYSTEM_UI_FLAG_FULLSCREEN or
                    View.SYSTEM_UI_FLAG_HIDE_NAVIGATION or
                    View.SYSTEM_UI_FLAG_LAYOUT_STABLE or
                    View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION or
                    View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN
                )
            }
        } catch (e: Exception) {
            // Fallback: some Samsung firmwares have issues with insetsController
            android.util.Log.w("Blent", "Immersive mode failed: ${e.message}")
        }
    }

}
