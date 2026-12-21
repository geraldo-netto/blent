package com.blent

import android.util.DisplayMetrics
import android.view.Display
import kotlin.math.roundToInt

internal data class LogicalPanel(val width: Int, val height: Int, val widthMm: Int, val heightMm: Int)

/** Stream geometry follows the logical display. The panel's physical size belongs to the display. */
internal class PanelGeometry {
    private var displayId: Int? = null
    private var sizeMm: Pair<Int, Int>? = null

    @Suppress("DEPRECATION")
    fun read(display: Display): LogicalPanel? {
        val metrics = DisplayMetrics().also(display::getRealMetrics)
        return observe(display.displayId, metrics)
    }

    fun observe(id: Int, metrics: DisplayMetrics): LogicalPanel? {
        val x = metrics.widthPixels
        val y = metrics.heightPixels
        if (x <= 0 || y <= 0) return null
        if (displayId != id) {
            displayId = id
            sizeMm = null
        }
        val rotated = x < y
        val (wide, high) = sizeMm ?: estimate(metrics, rotated).also { sizeMm = it } ?: (0 to 0)
        return if (rotated) LogicalPanel(y, x, wide, high) else LogicalPanel(x, y, wide, high)
    }

    private fun estimate(metrics: DisplayMetrics, rotated: Boolean): Pair<Int, Int>? {
        val x = millimetres(metrics.widthPixels, metrics.xdpi) ?: return null
        val y = millimetres(metrics.heightPixels, metrics.ydpi) ?: return null
        return if (rotated) y to x else x to y
    }

    private fun millimetres(pixels: Int, dpi: Float): Int? {
        if (!dpi.isFinite() || dpi <= 1f) return null
        return (pixels / dpi.toDouble() * 25.4).roundToInt().takeIf { it in 1..4095 }
    }
}
