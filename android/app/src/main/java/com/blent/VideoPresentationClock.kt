package com.blent

import kotlin.math.abs

/**
 * One decoder output thread owns these scalar timestamps. Missing captures
 * can span several ticks. The first picture after a gap goes straight to the
 * surface. No buffer, callback or native borrow is retained.
 */
internal class VideoPresentationClock(fps: Int) {
    init { require(fps in 10..90) }
    private val period = 1_000_000_000L / fps
    private var anchored = false
    private var lastArrival = 0L
    private var reserve = 0L
    private var correction = 0L

    /** Null requests immediate release. A timed release leads by at most 50 ms. */
    fun releaseTime(arrival: Long?, now: Long): Long? {
        if (arrival == null || now - arrival !in 0..120_000_000L) {
            anchored = false
            return null
        }
        val target = timestamp(arrival) ?: return null
        return target.takeIf { it - now > 0 }
    }

    private fun timestamp(now: Long): Long? {
        val elapsed = now - lastArrival
        lastArrival = now
        if (!anchored || elapsed !in 1..120_000_000L) {
            anchored = true
            reserve = 0
            correction = 0
            return null
        }
        reserve = minOf(45_000_000L, reserve + 15_000_000L)
        correction = (correction + tickCorrection(elapsed)).coerceIn(-5_000_000L, 5_000_000L)
        return now + reserve + correction
    }

    private fun tickCorrection(elapsed: Long): Long {
        val ticks = (elapsed + period / 2) / period
        val error = ticks * period - elapsed
        if (ticks == 0L || abs(error) > minOf(6_500_000L, period / 2)) return 0
        // Never stretch an already long hold to reach the next capture tick.
        return if (ticks > 2) minOf(0L, error) else error
    }
}
