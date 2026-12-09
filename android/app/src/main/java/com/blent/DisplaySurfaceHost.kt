package com.blent

import android.content.Context
import android.graphics.PixelFormat
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.widget.FrameLayout
import java.lang.ref.WeakReference

/** The Activity owns one SurfaceView. Each holder lifetime has a distinct generation.
 * Display-worker admission and retirement run on the application lane's main dispatcher. */
internal class DisplaySurfaceHost(context: Context, private val ready: (SurfaceView) -> Unit,
    private val destroyed: () -> Unit) : FrameLayout(context), SurfaceHolder.Callback {
    internal class Generation(host: DisplaySurfaceHost) {
        private val owner = WeakReference(host)
        private var lost = false

        fun producerLost() { lost = true }

        fun renewIfLost(): Boolean {
            if (lost) owner.get()?.renew(this)
            return lost
        }
    }

    var generation = Generation(this)
        private set
    private var view = SurfaceView(context)
    init { install() }

    private fun install() {
        view.holder.setFormat(PixelFormat.OPAQUE)
        view.holder.addCallback(this)
        addView(view)
    }

    override fun surfaceCreated(holder: SurfaceHolder) {
        if (holder === view.holder) ready(view)
    }

    override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) = surfaceCreated(holder)

    override fun surfaceDestroyed(holder: SurfaceHolder) {
        if (holder !== view.holder) return
        generation = Generation(this)
        destroyed()
    }

    private fun renew(original: Generation) {
        if (generation !== original) return
        val holder = view.holder
        holder.removeCallback(this)
        surfaceDestroyed(holder)
        removeView(view)
        view = SurfaceView(context)
        install()
    }
}
