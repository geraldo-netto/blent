package com.blent

import android.media.MediaCodec
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.Implementation
import org.robolectric.annotation.Implements
import org.robolectric.shadows.ShadowMediaCodec

@Implements(MediaCodec::class)
class VideoPacingCodecShadow : ShadowMediaCodec() {
    companion object {
        val presentations = mutableListOf<Pair<Int, Long?>>()
    }
    @Implementation override fun releaseOutputBuffer(index: Int, render: Boolean) {
        assertTrue(render)
        presentations.add(index to null)
    }
    @Implementation override fun releaseOutputBuffer(index: Int, timestampNs: Long) {
        presentations.add(index to timestampNs)
    }
}

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [27, 34], shadows = [VideoPacingCodecShadow::class])
class VideoPacingTest {
    @Test fun t2121ClockHandlesBurstsDiscontinuitiesAndClockWrap() {
        for (rate in 10..90) {
            val pacing = VideoPresentationClock(rate)
            val clock = { value: Long -> pacing.releaseTime(value, value) }
            val period = 1_000_000_000L / rate
            val start = Long.MAX_VALUE - period * 2
            assertNull(clock(start))
            assertEquals(15_000_000L, checkNotNull(clock(start + period)) - (start + period))
            assertEquals(30_000_000L, checkNotNull(clock(start + period * 2)) - (start + period * 2))
            val now = start + period * 3
            assertEquals(45_000_000L, checkNotNull(clock(now)) - now)
            assertEquals(45_000_000L, checkNotNull(clock(now + 1)) - (now + 1))
            assertNull(clock(now - period))
            assertNull(clock(now - period))
            assertNull(clock(now + 999_000_000L))
        }
        for (rate in listOf(Int.MIN_VALUE, -1, 0, 9, 91, Int.MAX_VALUE)) {
            assertThrows(IllegalArgumentException::class.java) { VideoPresentationClock(rate) }
        }
    }

    @Test fun t2121TimingStaysBoundedAndOrderedAcrossVariableAndSparseInput() {
        val random = java.util.Random(2121)
        for (rate in 10..90) {
            val pacing = VideoPresentationClock(rate)
            val clock = { value: Long -> pacing.releaseTime(value, value) }
            var now = 0L
            var previous = 0L
            repeat(512) {
                val gap = 1L + random.nextInt(160_000_000)
                now += gap
                val target = clock(now) ?: now
                assertTrue(target - now in 0L..50_000_000L)
                assertTrue(target >= previous)
                if (gap > 120_000_000) assertEquals(now, target)
                previous = target
            }
        }
    }

    @Test fun t2121LateOutputAndMissingOrRetiredArrivalCannotDelayAFrame() {
        val timing = FrameTiming()
        val epoch = timing.currentEpoch()
        timing.noteArrival(1, epoch, 0)
        assertEquals(0L, timing.arrivalFor(1, epoch))
        for (seq in 2..65) timing.noteArrival(seq, epoch, seq.toLong())
        assertNull(timing.arrivalFor(1, epoch))
        val next = timing.beginEpoch()
        timing.noteArrival(65, next, 200_000_000L)
        assertNull(timing.arrivalFor(65, epoch))
        val clock = VideoPresentationClock(60)
        assertNull(clock.releaseTime(null, 0))
        assertNull(clock.releaseTime(0L, 0L))
        assertNull(clock.releaseTime(33_000_000L, 67_000_000L))
        assertNull(clock.releaseTime(68_000_000L, 67_000_000L))
        assertNull(clock.releaseTime(70_000_000L, 300_000_000L))
    }

    @Test fun t2121ProductionDriverReanchorsOnItsFirstPicture() {
        val codec = MediaCodec.createDecoderByType("video/avc")
        val timing = FrameTiming()
        val driver = videoPacingDriver(60, timing, timing.currentEpoch())
        val policy = driver.policy(codec, { true }, { error("Pacing discarded a decoded output") })
        VideoPacingCodecShadow.presentations.clear()
        try {
            assertEquals(33, policy.release(4, 33))
            assertEquals(listOf(4 to null), VideoPacingCodecShadow.presentations)
        } finally { codec.release() }
    }

    @Test fun t2121WorkerRejectsMalformedPacingChoices() {
        val request = MediaTask.Display(AdbDisplayRoutes.create("a".repeat(64)), DecoderFormat("video/avc", 640, 480, 60), true)
        val message = org.json.JSONObject(MediaTaskJson.encode(request))
        assertEquals(request, MediaTaskJson.decode(message.toString()))
        for (bad in listOf("true", 1, org.json.JSONObject.NULL)) {
            message.put("smoothVideo", bad)
            assertThrows(IllegalArgumentException::class.java) { MediaTaskJson.decode(message.toString()) }
        }
        message.remove("smoothVideo")
        assertThrows(org.json.JSONException::class.java) { MediaTaskJson.decode(message.toString()) }
    }

    @Test fun t2121RegularVideoUsesEvenSurfaceTimestampsDespiteDecodeJitter() {
        val now = java.util.concurrent.atomic.AtomicLong(1_000_000_000L)
        val codec = MediaCodec.createDecoderByType("video/avc")
        val times = listOf(0, 34, 66, 101, 132, 168, 201)
        var live = true
        VideoPacingCodecShadow.presentations.clear()
        try {
            val clock = VideoPresentationClock(60)
            val policy = PresentDecodedOutput(codec, { seq ->
                val decodeDelay = (2L + seq % 8) * 1_000_000L
                clock.releaseTime(now.get(), now.get() + decodeDelay)
            }) { live }
            times.forEachIndexed { index, ms ->
                now.set(1_000_000_000L + ms * 1_000_000L)
                assertEquals(index + 91, policy.release(index, index + 91))
            }
            val emitted = VideoPacingCodecShadow.presentations
            assertEquals(times.indices.toList(), emitted.map { it.first })
            assertNull(emitted.first().second)
            val steady = emitted.takeLast(4).map { checkNotNull(it.second) }
            assertTrue(steady.zipWithNext().all { (a, b) -> b - a in 33_333_332L..33_333_334L })
            for (index in 3..6) {
                val lead = steady[index - 3] - (1_000_000_000L + times[index] * 1_000_000L)
                assertTrue(lead in 0L..50_000_000L)
            }
            now.addAndGet(187_000_000L)
            policy.release(7, 98)
            assertNull(emitted.last().second)
            live = false
            assertNull(policy.release(8, 99))
            assertEquals(8, emitted.size)
        } finally { codec.release() }
    }
}
