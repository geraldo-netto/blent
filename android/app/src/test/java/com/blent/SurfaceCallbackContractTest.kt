package com.blent

import android.view.SurfaceView
import android.view.View
import android.view.ViewGroup
import androidx.test.espresso.IdlingRegistry
import androidx.test.espresso.IdlingResource
import java.util.concurrent.atomic.AtomicInteger
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.runtime.Composable
import org.robolectric.Robolectric
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.LooperMode
import org.robolectric.shadows.ShadowSurfaceView.FakeSurfaceHolder

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [27, 34])
@LooperMode(LooperMode.Mode.PAUSED)
class SurfaceCallbackContractTest {
    private fun withSurface(content: @Composable () -> Unit, check: (SurfaceView, FakeSurfaceHolder) -> Unit) {
        Robolectric.buildActivity(ComponentActivity::class.java).use { controller ->
            val activity = controller.setup().get()
            activity.setContent { BlentTheme { content() } }
            val decor = activity.window.decorView
            val size = View.MeasureSpec.makeMeasureSpec(800, View.MeasureSpec.EXACTLY)
            decor.measure(size, size)
            decor.layout(0, 0, 800, 800)
            val view = checkNotNull(surface(activity.findViewById(android.R.id.content)))
            check(view, view.holder as FakeSurfaceHolder)
        }
    }

    private fun independentSurfaceCheck(check: () -> Unit) {
        val polls = AtomicInteger()
        val unrelated = object : IdlingResource {
            override fun getName() = "T1848 unrelated Espresso resource"
            override fun isIdleNow(): Boolean { polls.incrementAndGet(); return true }
            override fun registerIdleTransitionCallback(callback: IdlingResource.ResourceCallback) {}
        }
        IdlingRegistry.getInstance().register(unrelated)
        try {
            check()
            assertEquals("T1848 surface callbacks waited on unrelated work", 0, polls.get())
        } finally { IdlingRegistry.getInstance().unregister(unrelated) }
    }

    @Test fun t497_surfaceRetirementAllowsAnAbsentObserver() = independentSurfaceCheck {
        var ready: SurfaceView? = null
        withSurface({ BlentMain(onSurfaceReady = { ready = it }) }) { view, holder ->
            val callback = holder.callbacks.single()
            callback.surfaceCreated(holder)
            assertSame(view, ready)
            callback.surfaceDestroyed(holder)
            assertEquals(1, holder.callbacks.size)
        }
    }

    @Test fun t2103LateHolderAndWorkerCallbacksCannotReplaceTheNextSurface() {
        var ready: SurfaceView? = null
        var destroyed = 0
        withSurface({ BlentMain({ ready = it }, onSurfaceDestroyed = { destroyed++ }) }) { view, holder ->
            val host = view.parent as DisplaySurfaceHost
            val old = host.generation
            assertFalse(old.renewIfLost())
            val callback = holder.callbacks.single()
            callback.surfaceDestroyed(holder)
            callback.surfaceCreated(holder)
            old.producerLost()
            assertTrue(old.renewIfLost())
            assertSame(view, host.getChildAt(0))

            val used = host.generation
            used.producerLost()
            assertTrue(used.renewIfLost())
            val fresh = host.getChildAt(0) as SurfaceView
            assertNotSame(view, fresh)
            val freshHolder = fresh.holder as FakeSurfaceHolder
            freshHolder.callbacks.single().surfaceCreated(freshHolder)
            val count = destroyed
            callback.surfaceChanged(holder, android.graphics.PixelFormat.OPAQUE, 800, 600)
            callback.surfaceDestroyed(holder)
            assertSame(fresh, ready)
            assertEquals(count, destroyed)
            assertTrue(used.renewIfLost())
            assertSame(fresh, host.getChildAt(0))
            assertFalse(host.generation.renewIfLost())
        }
    }

    private fun surface(view: View): SurfaceView? {
        if (view is SurfaceView) return view
        if (view !is ViewGroup) return null
        for (index in 0 until view.childCount) surface(view.getChildAt(index))?.let { return it }
        return null
    }

    @Test fun t497_surfaceCallbacksPublishCurrentViewAndRetireOnDestruction() {
        val ready = mutableListOf<SurfaceView>()
        var destroyed = 0
        withSurface({
            BlentMain(onSurfaceReady = { ready.add(it) }, onSurfaceDestroyed = { destroyed++ })
        }) { view, holder ->
            val callbacks = holder.callbacks.toList()
            assertEquals(1, callbacks.size)
            ready.clear()
            callbacks.single().surfaceCreated(holder)
            callbacks.single().surfaceChanged(holder, android.graphics.PixelFormat.OPAQUE, 0, Int.MAX_VALUE)
            assertEquals(listOf(view, view), ready)
            val before = destroyed
            callbacks.single().surfaceDestroyed(holder)
            assertEquals(before + 1, destroyed)
        }
    }
}
