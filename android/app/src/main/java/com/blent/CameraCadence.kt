package com.blent

import android.hardware.camera2.CameraCaptureSession
import android.hardware.camera2.CaptureRequest

/** One peer's Camera2 starts. No clock comparison with the host. */
internal class CameraCadence : CameraCaptureSession.CaptureCallback() {
    private val times = LongArray(255)
    private var last = -1L
    private var cursor = 0
    private var used = 0

    override fun onCaptureStarted(session: CameraCaptureSession, request: CaptureRequest,
                                  timestamp: Long, frameNumber: Long) {
        record(timestamp, System.nanoTime())
    }

    @Synchronized fun record(timestamp: Long, now: Long) {
        if (timestamp <= last) return
        last = timestamp
        times[cursor] = now
        cursor = (cursor + 1) % times.size
        used = minOf(used + 1, times.size)
    }

    // One byte in half-FPS units. Zero means unavailable or expired.
    @Synchronized fun recent(now: Long): Int {
        var count = 0
        for (i in 0 until used) {
            if (now - times[i] in 0L until 2_000_000_000L) count++
        }
        return count
    }
}
