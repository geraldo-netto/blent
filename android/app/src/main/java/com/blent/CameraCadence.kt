package com.blent

import android.hardware.camera2.CameraCaptureSession
import android.hardware.camera2.CaptureRequest

/** One peer's Camera2 starts. No clock comparison with the host. */
internal class CameraCadence : CameraCaptureSession.CaptureCallback() {
    private val times = LongArray(255)
    private val sensors = LongArray(255)
    var realtime = false
    private var last = -1L
    private var cursor = 0
    private var used = 0

    override fun onCaptureStarted(session: CameraCaptureSession, request: CaptureRequest,
                                  timestamp: Long, frameNumber: Long) {
        record(timestamp, android.os.SystemClock.elapsedRealtimeNanos())
    }

    @Synchronized fun record(timestamp: Long, now: Long) {
        if (timestamp <= last) return
        last = timestamp
        sensors[cursor] = timestamp
        times[cursor] = now
        cursor = (cursor + 1) % times.size
        used = minOf(used + 1, times.size)
    }

    // Match exact Camera2 timestamps at codec precision. No nearest-neighbour
    // assignment when the platform rebases PTS or delivers callbacks late.
    @Synchronized fun marker(pts: Long, encoded: Long, previousAck: Long): ByteArray {
        val index = (0 until used).singleOrNull { sensors[it] / 1000 == pts }
            ?: return byteArrayOf()
        val origin = if (realtime) sensors[index] else times[index]
        return timingSei(sensors[index], origin, encoded, previousAck, realtime)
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

// Annex B user_data_unregistered. Fixed ASCII hex cannot emulate a start code.
// All durations are local to Android. The host brackets the unknown offset.
internal fun timingSei(id: Long, origin: Long, encoded: Long, previousAck: Long, realtime: Boolean): ByteArray {
    if (origin < 0 || origin > encoded || previousAck !in 1..encoded) return byteArrayOf()
    val body = "BlentCameraFrame" + (if (realtime) "S" else "C") +
        listOf(id, encoded - origin, encoded - previousAck).joinToString("") { it.toString(16).padStart(16, '0') }
    return byteArrayOf(0, 0, 0, 1, 6, 5, 65) + body.toByteArray(Charsets.US_ASCII) + 0x80.toByte()
}
