package com.blent

import android.graphics.drawable.AdaptiveIconDrawable
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [27, 34])
class LauncherIconTest {
    @Test fun t1164PackagedLauncherKeepsAdaptiveLayers() {
        val app = RuntimeEnvironment.getApplication()
        for (density in listOf(160, 240, 320, 480, 640)) {
            val icon = app.resources.getDrawableForDensity(R.mipmap.ic_launcher, density, app.theme)
            assertTrue("T2046 expected adaptive icon at ${density}dpi", icon is AdaptiveIconDrawable)
            val adaptive = icon as AdaptiveIconDrawable
            assertNotNull(adaptive.background)
            assertNotNull(adaptive.foreground)
        }
    }

    @Test @Config(sdk = [34]) fun t1166PackagedLauncherProvidesMonochromeLayer() {
        val app = RuntimeEnvironment.getApplication()
        val icon = app.getDrawable(R.mipmap.ic_launcher) as AdaptiveIconDrawable
        assertNotNull("T1166 themed launcher has no monochrome layer", icon.monochrome)
        assertTrue(icon.monochrome!!.intrinsicWidth > 0)
        assertTrue(icon.monochrome!!.intrinsicHeight > 0)
    }
}
