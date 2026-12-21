package com.blent

import android.util.DisplayMetrics
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [27, 34])
class PanelGeometryTest {
    private fun metrics(width: Int, height: Int, xDpi: Float, yDpi: Float) = DisplayMetrics().apply {
        widthPixels = width
        heightPixels = height
        xdpi = xDpi
        ydpi = yDpi
    }

    @Test fun t2849InvalidMeasurementCanRecoverAndNewDisplayReplacesPhysicalSize() {
        val geometry = PanelGeometry()
        assertNull(geometry.observe(0, metrics(0, 800, 150f, 150f)))
        for (invalid in listOf(Float.NaN, Float.POSITIVE_INFINITY, 0f, 1f, 2f, Float.MAX_VALUE)) {
            assertEquals(LogicalPanel(1280, 800, 0, 0), geometry.observe(0, metrics(1280, 800, invalid, 150f)))
        }
        assertEquals(LogicalPanel(1280, 800, 217, 127), geometry.observe(0, metrics(1280, 800, 150f, 160f)))
        assertEquals(LogicalPanel(1280, 800, 217, 127), geometry.observe(0, metrics(800, 1280, 160f, 150f)))
        assertEquals(LogicalPanel(1280, 800, 163, 102), geometry.observe(1, metrics(800, 1280, 200f, 200f)))
    }
}
