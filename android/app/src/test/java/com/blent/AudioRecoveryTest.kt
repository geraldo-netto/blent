package com.blent

import org.junit.Assert.*
import org.junit.Test

class AudioRecoveryTest {
    @Test fun t2035ExpectedOutputFlushPreservesFreshAudioOnce() {
        var now = 0L
        val queue = AudioPlaybackQueue(20) { now }
        fun offer(id: Int) = queue.offer(AudioBlock(ShortArray(960) { id.toShort() }, discontinuity = id == 1))
        offer(1); offer(2)
        queue.nativeClock(AudioClockSample(1, 960, 1000))
        assertTrue(queue.poll()!!.discontinuity)
        for (frame in 2..6) {
            now += 10
            offer(frame + 1)
            queue.nativeClock(AudioClockSample(2, frame * 480L, now * 1_000_000))
            val fresh = queue.poll()
            assertEquals("T2035 fresh block after the acknowledged flush", frame, fresh?.samples?.first()?.toInt())
            assertFalse(fresh!!.discontinuity)
        }
        queue.nativeClock(AudioClockSample(3, 0, 100_000_000))
        assertNull("an independent native reset must discard buffered audio", queue.poll())
        offer(8); offer(9)
        assertTrue(queue.poll()!!.discontinuity)
    }

    @Test fun t1575MaximumPrefillRetainsOneBlockOfArrivalJitter() {
        for (delta in 0..11) {
            var now = 0L
            val queue = AudioPlaybackQueue(200) { now }
            repeat(20) { index ->
                now = index * 10L
                queue.offer(AudioBlock(ShortArray(960) { (index + 1).toShort() }))
            }
            now = 200L + delta
            assertEquals("T1575 jitter $delta ms", if (delta <= 10) 1 else null,
                queue.poll()?.samples?.first()?.toInt())
        }
    }

    @Test fun t1584AllTargetsKeepOneJitterBlockAndBoundSurplus() {
        for (target in 2..20) {
            for (count in target..25) {
                val queue = AudioPlaybackQueue(target * 10) { 0 }
                repeat(count) { index -> queue.offer(AudioBlock(ShortArray(960) { index.toShort() })) }
                val capacity = minOf(count, maxOf(20, target + 1))
                val retained = if (capacity > target + 1) target else capacity
                val output = queue.poll()!!
                assertEquals(count - retained, output.samples[0].toInt())
                assertEquals(retained != count, output.discontinuity)
            }
        }
    }

    @Test fun t1584RepeatedStallsReturnToTargetWithOneDiscontinuity() {
        var now = 0L
        val queue = AudioPlaybackQueue(40) { now }
        var sequence = 0
        repeat(3) {
            repeat(6) {
                now = sequence * 10L
                queue.offer(AudioBlock(ShortArray(960) { sequence.toShort() }))
                sequence++
            }
            now += 10
            val output = queue.poll()!!
            assertEquals("T1584 stale playback backlog", sequence - 4, output.samples[0].toInt())
            assertTrue(output.discontinuity)
            val next = queue.poll()!!
            assertEquals(sequence - 3, next.samples[0].toInt())
            assertFalse(next.discontinuity)
        }
    }
}
