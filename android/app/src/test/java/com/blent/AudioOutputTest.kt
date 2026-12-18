package com.blent

import java.io.ByteArrayOutputStream
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.*
import org.junit.Assert.*
import org.junit.Test

class AudioOutputTest {
    private class Focus : OutputFocus {
        private val paused = MutableStateFlow(false)
        var pause: Boolean get() = paused.value; set(value) { paused.value = value }
        var closes = 0
        override suspend fun awaitReady() { paused.first { !it } }
        override fun paused() = pause
        override fun close() { closes++ }
    }
    private class Track : OutputTrack {
        var plays = 0; var flushes = 0; var closes = 0; var routeId: Int? = null
        var stamp: AudioClockSample? = null
        override fun clockSample() = stamp ?: super<OutputTrack>.clockSample()
        var closing: (() -> Unit)? = null
        var result: (Int) -> OutputWrite = { OutputWrite(minOf(it, 60)) }
        val data = ByteArrayOutputStream()
        var borrowed: ShortArray? = null
        override fun play() { plays++ }
        override fun flush() { flushes++ }
        override fun route() = routeId
        override fun description() = "fixture track"
        override fun write(samples: ShortArray, offset: Int, count: Int): OutputWrite {
            borrowed = samples
            val answer = result(count)
            if (answer.samples in 0..count) {
                for (index in offset until offset + answer.samples) {
                    data.write(samples[index].toInt() and 255)
                    data.write(samples[index].toInt() shr 8 and 255)
                }
            }
            return answer
        }
        override fun close() { closes++; closing?.invoke() }
    }
    private fun stereoSamples() = ShortArray(960) { if (it % 2 == 0) 1234 else -4321 }
    private suspend fun rejects(action: suspend () -> Unit) {
        try { action(); fail("T719 invalid playback accepted") } catch (_: IllegalArgumentException) {}
    }
    @Test fun t2026ExpiredRemainderNeverReachesTrack() = runBlocking {
        for (target in listOf(40, 200)) for (first in listOf(0, 60)) {
            val limit = if (target == 200) 210L else 200L
            var now = limit - 1
            var calls = 0
            val track = Track()
            track.result = { count ->
                calls++
                now = limit + 1
                OutputWrite(if (calls == 1) first else count)
            }
            AudioOutput(AudioBufferBudget(target), { track }, Focus()) { now }.use { output ->
                assertEquals(SpeakerWrite.Reset, output.write(stereoSamples(), 0, false))
                assertEquals(1, calls)
                assertEquals(first * 2, track.data.size())
                assertEquals(1, track.flushes)
            }
        }
    }

    @Test fun t1575OutputSharesTheMaximumQueueAge() = runBlocking {
        var now = 210L
        val track = Track()
        AudioOutput(AudioBufferBudget(200), { track }, Focus()) { now }.use { output ->
            output.start()
            assertEquals(SpeakerWrite.Written, output.write(stereoSamples(), 0, false))
            now++
            assertEquals(SpeakerWrite.Reset, output.write(stereoSamples(), 0, false))
        }
    }
    @Test fun t801_pauseFlushesOnceAndWaitsUntilFocusResumesOrCallerCancels() = runBlocking {
        val track = Track(); val focus = Focus()
        val output = AudioOutput(AudioBufferBudget(40), { track }, focus) { 0 }
        try {
            output.start(); output.awaitReady(); focus.pause = true
            val parked = launch(start = CoroutineStart.UNDISPATCHED) { output.awaitReady() }
            assertTrue(parked.isActive); assertEquals(1, track.flushes)
            focus.pause = false; parked.join()
            assertEquals(SpeakerWrite.Written, output.write(stereoSamples(), 0, false))
            assertEquals(2, track.plays)
            focus.pause = true
            val cancelled = launch(start = CoroutineStart.UNDISPATCHED) { output.awaitReady() }
            cancelled.cancelAndJoin(); assertTrue(cancelled.isCancelled)
            assertEquals(2, track.flushes)
        } finally { output.close() }
        try { output.awaitReady(); fail("T801 closed output waited") } catch (_: IllegalStateException) {}
    }

    @Test fun t797_outputBorrowsOwnedSamplesAndCancellationStopsZeroProgress() = runBlocking {
        val track = Track()
        val focus = Focus()
        val samples = stereoSamples()
        val original = samples.clone()
        AudioOutput(AudioBufferBudget(40), { track }, focus) { 0 }.use { output ->
            assertEquals(SpeakerWrite.Written, output.write(samples, 0, false))
            assertSame("T797 portable output staged a PCM copy", samples, track.borrowed)
            assertArrayEquals(original, samples)
            val actual = ShortArray(960)
            java.nio.ByteBuffer.wrap(track.data.toByteArray()).order(java.nio.ByteOrder.LITTLE_ENDIAN).asShortBuffer().get(actual)
            assertArrayEquals(original, actual)
            val entered = CompletableDeferred<Unit>()
            track.result = { entered.complete(Unit); OutputWrite(0) }
            val writer = launch { output.write(samples, 0, false) }
            entered.await()
            writer.cancelAndJoin()
            assertTrue(writer.isCancelled)
            assertArrayEquals(original, samples)
        }
        assertEquals(1, track.closes)
        assertEquals(1, focus.closes)
    }

    private fun seedCorrected(queue: AudioPlaybackQueue, base: Int) {
        repeat(3) { block -> queue.offer(AudioBlock(ShortArray(960) { (base + block * 960 + it).toShort() })) }
        // An integer offset remains when drift returns to zero.
        AudioPlaybackQueue::class.java.getDeclaredField("offset").apply { isAccessible = true }.setInt(queue, 1)
    }

    @Test fun t2464_correctedSamplesReuseOnlyAfterTheOriginalPartialWriteRetires() = runBlocking {
        val track = Track()
        val queue = AudioPlaybackQueue(20) { 0 }
        seedCorrected(queue, 100)
        val first = queue.poll()!!
        val original = first.samples.clone()
        assertEquals(102.toShort(), original[0])
        AudioOutput(AudioBufferBudget(20), { track }, Focus()) { 0 }.use { output ->
            assertEquals(SpeakerWrite.Written, output.write(first.samples, first.at, first.discontinuity))
            val received = ShortArray(960)
            java.nio.ByteBuffer.wrap(track.data.toByteArray()).order(java.nio.ByteOrder.LITTLE_ENDIAN).asShortBuffer().get(received)
            assertArrayEquals(original, received)

            val second = queue.poll()!!
            val snapshot = second.samples.clone()
            assertEquals(1062.toShort(), snapshot[0])
            var calls = 0
            track.result = { OutputWrite(if (calls++ == 0) 2 else 0) }
            val writer = launch(start = CoroutineStart.UNDISPATCHED) {
                output.write(second.samples, second.at, second.discontinuity)
            }
            assertEquals(2, calls)
            assertSame(second.samples, track.borrowed)
            queue.pause()
            assertArrayEquals(snapshot, second.samples)
            writer.cancelAndJoin()
            assertEquals(1924, track.data.size())

            seedCorrected(queue, 400)
            val replacement = queue.poll()!!
            assertEquals(402.toShort(), replacement.samples[0])
            assertSame("T2464 successful write did not return corrected scratch", first.samples, second.samples)
            assertSame("T2464 cancelled write did not retire before reuse", second.samples, replacement.samples)
        }
    }

    @Test fun t720_nativeEpochChangesOnFlushPauseAndRecreation() = runBlocking {
        val focus = Focus(); val first = Track(); val second = Track(); var opens = 0
        first.stamp = AudioClockSample(8, 480, 10_000_001); second.stamp = first.stamp
        AudioOutput(AudioBufferBudget(40), { if (opens++ == 0) first else second }, focus) { 0 }.use { output ->
            output.start(); val initial = output.clockSample()!!
            assertEquals(1, initial.epoch); assertEquals(480, initial.frames)
            assertEquals(SpeakerWrite.Written, output.write(stereoSamples(), 0, true))
            assertEquals(2, output.clockSample()!!.epoch)
            focus.pause = true; assertEquals(SpeakerWrite.Paused, output.write(stereoSamples(), 0, false))
            assertEquals(3, output.clockSample()!!.epoch)
            focus.pause = false; first.result = { OutputWrite(0, true) }
            assertEquals(SpeakerWrite.Reset, output.write(stereoSamples(), 0, false))
            assertEquals(4, output.clockSample()!!.epoch)
            second.stamp = null; assertNull(output.clockSample())
        }
    }
    @Test fun t719_partialWritesRetainStereoAndFocusFlushesStaleSamples() = runBlocking {
        val focus = Focus(); val track = Track(); var now = 0L
        val output = AudioOutput(AudioBufferBudget(40), { track }, focus) { now }
        output.start(); assertEquals(1, track.plays); assertEquals("fixture track", output.description())
        assertEquals(SpeakerWrite.Written, output.write(stereoSamples(), 0, false))
        assertArrayEquals(byteArrayOf(0xd2.toByte(), 4, 0x1f, 0xef.toByte()), track.data.toByteArray().copyOf(4))
        assertEquals(1920, track.data.size())
        focus.pause = true; assertTrue(output.paused)
        assertEquals(SpeakerWrite.Paused, output.write(stereoSamples(), 0, false)); assertEquals(1, track.flushes)
        assertEquals(1920, track.data.size())
        focus.pause = false; assertEquals(SpeakerWrite.Written, output.write(stereoSamples(), 0, true))
        assertEquals(2, track.flushes); assertEquals(3, track.plays)
        now = 201
        assertEquals(SpeakerWrite.Reset, output.write(stereoSamples(), 0, false)); assertEquals(3, track.flushes)
        assertEquals(3840, track.data.size())
        output.close(); output.close(); assertEquals(1, track.closes); assertEquals(1, focus.closes)
        try { output.start(); fail("closed track started") } catch (_: IllegalStateException) {}
    }
    @Test fun t719_deadTrackRecreationDropsCurrentBlockAndRetainsRoute() = runBlocking {
        val focus = Focus(); val first = Track(); val replacement = Track(); var opens = 0
        first.routeId = 1; replacement.routeId = 1
        first.result = { OutputWrite(0, true) }
        AudioOutput(AudioBufferBudget(40), { if (opens++ == 0) first else replacement }, focus) { 0 }.use { output ->
            output.start(); assertEquals(SpeakerWrite.Reset, output.write(stereoSamples(), 0, false))
            assertEquals(1, first.closes); assertEquals(1, replacement.plays)
            assertEquals(SpeakerWrite.Written, output.write(stereoSamples(), 0, false))
            replacement.routeId = 3
            try { output.write(stereoSamples(), 0, false); fail("changed route allowed") } catch (_: IllegalStateException) {}
        }
        assertEquals(1, replacement.closes); assertEquals(1, focus.closes)
    }
    /** T1970: recreation keeps the admitted route; only explicit Start may admit another. */
    @Test fun t1970_recreationPreservesTheAdmittedRoute() = runBlocking {
        suspend fun recreated(original: Int?, replacementRoute: Int?, check: suspend (AudioOutput, Track) -> Unit) {
            val first = Track(); val replacement = Track(); var opens = 0
            first.routeId = original; replacement.routeId = replacementRoute
            first.result = { OutputWrite(0, true) }
            AudioOutput(AudioBufferBudget(40), { if (opens++ == 0) first else replacement }, Focus()) { 0 }.use { output ->
                output.start(); assertEquals(SpeakerWrite.Reset, output.write(stereoSamples(), 0, false))
                check(output, replacement)
            }
            assertEquals(1, first.closes); assertEquals(1, replacement.closes)
        }
        recreated(1, 1) { output, replacement ->
            assertEquals(SpeakerWrite.Written, output.write(stereoSamples(), 0, false))
            assertEquals(1920, replacement.data.size())
        }
        recreated(1, 2) { output, replacement ->
            try { output.write(stereoSamples(), 0, false); fail("T1970 recreation admitted a different route") }
            catch (error: IllegalStateException) { assertEquals("Audio route changed. Start again on your computer.", error.message) }
            assertEquals("T1970 audio reached a different route", 0, replacement.data.size())
        }
        recreated(null, 2) { output, replacement ->
            assertEquals(SpeakerWrite.Written, output.write(stereoSamples(), 0, false))
            replacement.routeId = 3
            try { output.write(stereoSamples(), 0, false); fail("T1970 changed replacement route allowed") } catch (_: IllegalStateException) {}
            assertEquals(1920, replacement.data.size())
        }
    }
    @Test fun t719_invalidNativeCountsClockAndCompleteWriteDeadline() = runBlocking {
        for (count in listOf(Int.MIN_VALUE, -1, 1, 3, 959, 961, Int.MAX_VALUE)) {
            val track = Track(); track.result = { OutputWrite(count) }
            AudioOutput(AudioBufferBudget(40), { track }, Focus()) { 0 }.use { output -> rejects { output.write(stereoSamples(), 0, false) } }
        }
        val track = Track(); val focus = Focus(); var now = 0L
        AudioOutput(AudioBufferBudget(40), { track }, focus) { now }.use { output ->
            for (size in listOf(0, 1, 959, 961, 1920)) rejects { output.write(ShortArray(size), 0, false) }
            rejects { output.write(stereoSamples(), -1, false) }
            try { output.write(stereoSamples(), 1, false); fail("future block accepted") } catch (_: IllegalStateException) {}
            track.result = { now += 50; OutputWrite(2) }
            try { output.write(stereoSamples(), 0, false); fail("partial progress restarted deadline") }
            catch (error: IllegalStateException) { assertEquals("Speaker playback stalled.", error.message) }
            now = 0; var writes = 0
            track.result = { if (writes++ == 0) OutputWrite(0) else OutputWrite(it) }
            assertEquals(SpeakerWrite.Written, output.write(stereoSamples(), 0, false)); assertEquals(2, writes)
            track.result = { now = -1; OutputWrite(2) }
            try { output.write(stereoSamples(), 0, false); fail("backwards write clock") } catch (_: IllegalStateException) {}
        }
        val badDead = Track(); badDead.result = { OutputWrite(2, true) }
        AudioOutput(AudioBufferBudget(40), { badDead }, Focus()) { 0 }.use { output -> rejects { output.write(stereoSamples(), 0, false) } }
    }
    @Test fun t719_openAndCloseFailuresStillReleaseFocus() {
        val opening = Focus()
        try { AudioOutput(AudioBufferBudget(40), { error("open failed") }, opening) { 0 }; fail("open failure hidden") }
        catch (error: IllegalStateException) { assertEquals("open failed", error.message) }
        assertEquals(1, opening.closes)
        val closing = Focus(); val track = Track(); track.closing = { error("close failed") }
        val output = AudioOutput(AudioBufferBudget(40), { track }, closing) { 0 }
        try { output.close(); fail("close failure hidden") } catch (_: IllegalStateException) {}
        output.close(); assertEquals(1, closing.closes); assertEquals(1, track.closes)
    }
}
