package com.blent

import java.io.IOException
import java.nio.ByteBuffer
import java.nio.ByteOrder
import org.junit.Assert.*
import org.junit.Test
import okio.Buffer
import okio.Sink
import okio.Timeout
import okio.buffer

class AudioPacketsTest {
    private class MicrophoneSink(private val failFlush: Boolean = false) : Sink {
        val bytes = Buffer()
        override fun write(source: Buffer, byteCount: Long) = bytes.write(source, byteCount)
        override fun flush() {
            if (failFlush) throw IOException("fixture microphone flush")
        }
        override fun timeout() = Timeout.NONE
        override fun close() {}
    }

    @Test fun t2559BulkPcmPreservesSignedGainClippingAndExistingFrames() {
        val levels = shortArrayOf(Short.MIN_VALUE, -31001, -101, -1, 0, 1, 77, 29000, Short.MAX_VALUE)
        for (direction in 1..2) {
            val wire = microphoneWire(direction)
            val device = MicrophoneSink()
            val sink = device.buffer()
            val pcm = ShortArray(480 * direction) { levels[it % levels.size] }
            val snapshot = pcm.clone()
            val gains = listOf(0, 53, 100, 200)
            for ((seq, gain) in gains.withIndex()) wire.send(sink, pcm, seq + 1L, gain)
            for ((seq, gain) in gains.withIndex()) checkMicrophoneRecord(device.bytes, seq, gain, snapshot)
            for (gain in listOf(-1, 201)) {
                assertThrows(IllegalArgumentException::class.java) { wire.send(sink, pcm, 5, gain) }
                assertEquals(0L, device.bytes.size)
            }
            assertArrayEquals(snapshot, pcm)
        }
    }

    @Test fun t2559FailedFlushLeavesSequenceAndTimestampUnpublished() {
        val wire = microphoneWire(1)
        val pcm = ShortArray(480) { -101 }
        val failing = MicrophoneSink(failFlush = true)
        assertThrows(IOException::class.java) { wire.send(failing.buffer(), pcm, 1, 53) }
        checkMicrophoneRecord(failing.bytes, 0, 53, pcm)
        val fresh = MicrophoneSink()
        wire.send(fresh.buffer(), pcm, 1, 53)
        checkMicrophoneRecord(fresh.bytes, 0, 53, pcm)
    }

    private fun microphoneWire(direction: Int): AudioWire {
        val endpoint = AudioEndpoint("a".repeat(64), 1234, direction, 1, 40, false)
        val reply = Buffer().writeUtf8(endpoint.token).writeUtf8("BLAUD002").writeUtf8("b".repeat(64))
            .writeLong(7).writeByte(direction).writeByte(direction).writeInt(48000).writeShort(480)
            .writeByte(1).writeByte(0).writeShort(40)
        return AudioWire(endpoint).also { it.negotiate(reply) }
    }

    private fun checkMicrophoneRecord(received: Buffer, sequence: Int, gain: Int, pcm: ShortArray) {
        assertEquals(7L, received.readLong())
        assertEquals(sequence.toLong(), received.readLong())
        assertEquals(sequence + 1L, received.readLong())
        assertEquals((pcm.size * 2 + 24).toShort(), received.readShort())
        assertEquals((pcm.size / 480).toByte(), received.readByte())
        assertEquals(0.toByte(), received.readByte())
        assertArrayEquals(ByteArray(24), received.readByteArray(24))
        val expected = ByteBuffer.allocate(pcm.size * 2).order(ByteOrder.LITTLE_ENDIAN)
        for (sample in pcm) {
            val scaled = (sample.toLong() * gain / 100L).coerceIn(Short.MIN_VALUE.toLong(), Short.MAX_VALUE.toLong())
            expected.putShort(scaled.toShort())
        }
        assertArrayEquals(expected.array(), received.readByteArray(pcm.size * 2L))
    }

    @Test fun t1588PreparedDeviceCannotAdvertiseTheUnavailableSentinel() {
        for (direction in 1..2) {
            val wire = AudioWire(AudioEndpoint("a".repeat(64), 1234, direction, 1, 40, false))
            for (aec in listOf(false, true)) {
                val sink = Buffer()
                assertThrows(IllegalArgumentException::class.java) { wire.request(sink, 0, aec) }
                assertEquals(0L, sink.size)
            }
        }
    }

    private fun packet(sequence: Long, time: Long, direction: Int = 2): ByteArray {
        val buffer = Buffer().writeLong(7).writeLong(sequence).writeLong(time)
            .writeShort(960 * direction + 24).writeByte(direction).writeByte(0).write(ByteArray(24))
        repeat(480 * direction) { buffer.writeShortLe(if (it % 2 == 0) 1234 else -4321) }
        return buffer.readByteArray()
    }
    @Test fun t797_payloadStagingDoesNotAllocatePerPacketOrAliasOwnedPcm() {
        val source = Buffer().write(packet(0, 1)).write(packet(1, 2))
        var payloadCopies = 0
        var headerCopies = 0
        val counted = java.lang.reflect.Proxy.newProxyInstance(okio.BufferedSource::class.java.classLoader,
            arrayOf(okio.BufferedSource::class.java)) { _, method, args ->
            if (method.name == "readByteArray" && args?.firstOrNull() == 28L) headerCopies++
            if (method.name == "readByteArray" && args?.firstOrNull() == 1920L) payloadCopies++
            try { method.invoke(source, *(args ?: emptyArray())) }
            catch (error: java.lang.reflect.InvocationTargetException) { throw error.targetException }
        } as okio.BufferedSource
        val reader = AudioPackets(7, 2)
        val first = reader.read(counted) { true }!!
        val saved = first.samples.clone()
        val second = reader.read(counted) { true }!!
        assertArrayEquals(saved, first.samples)
        assertNotSame(first.samples, second.samples)
        second.samples.fill(0)
        assertArrayEquals(saved, first.samples)
        assertEquals("T2324 allocates header byte arrays", 0, headerCopies)
        assertEquals("T797 allocates payload bytes before owned PCM", 0, payloadCopies)
    }

    @Test fun t2463_focusChangesDuringFragmentedDrainBeforePcmAdmission() {
        val reader = AudioPackets(7, 2)
        val queue = AudioPlaybackQueue(20) { 0 }
        val oldEpoch = queue.focusEpoch
        val wire = Buffer().write(packet(0, 1))
        val fragmented = object : okio.ForwardingSource(wire) {
            private var changed = false
            override fun read(sink: Buffer, byteCount: Long): Long {
                val read = super.read(sink, minOf(byteCount, 127))
                if (!changed) { changed = true; queue.pause() }
                return read
            }
        }.buffer()
        val discarded = reader.read(fragmented) {
            assertTrue(wire.exhausted())
            queue.focusEpoch === oldEpoch
        }
        assertNull(discarded)
        val current = queue.focusEpoch
        val first = reader.read(Buffer().write(packet(1, 2))) { true }!!
        assertFalse(first.discontinuity)
        queue.received(oldEpoch, first)
        queue.received(current, reader.read(Buffer().write(packet(2, 3))) { true }!!)
        assertNull(queue.poll())
        queue.received(current, reader.read(Buffer().write(packet(3, 4))) { true }!!)
        assertArrayEquals(first.samples, queue.poll()!!.samples)
    }

    @Test fun t2463_incompleteOrInvalidDiscardCannotAdvanceReceipt() {
        val reader = AudioPackets(7, 2)
        val complete = packet(0, 1)
        val short = Buffer().write(complete, 0, complete.size - 1)
        assertThrows(java.io.EOFException::class.java) { reader.read(short) { error("partial frame reached focus gate") } }
        val invalidClock = complete.clone().apply { this[35] = 1 }
        assertThrows(IllegalArgumentException::class.java) {
            reader.read(Buffer().write(invalidClock)) { error("invalid clock reached focus gate") }
        }
        assertNull(reader.read(Buffer().write(complete)) { false })
        assertThrows(IllegalArgumentException::class.java) {
            reader.read(Buffer().write(complete)) { error("duplicate reached focus gate") }
        }
        val next = reader.read(Buffer().write(packet(1, 2))) { true }!!
        assertFalse(next.discontinuity)
        assertEquals(1234.toShort(), next.samples[0])
    }

    @Test fun t719_frameBoundsReplayGapsAndUnsignedClocks() {
        for (direction in 1..2) {
            val reader = AudioPackets(7, direction)
            val first = reader.read(Buffer().write(packet(0, 1, direction))) { true }!!
            assertFalse(first.discontinuity)
            assertEquals(480 * direction, first.samples.size)
            assertTrue(first.samples.withIndex().all { (i, v) -> v.toInt() == if (i % 2 == 0) 1234 else -4321 })
            for ((sequence, time) in listOf(0L to 2L, 1L to 1L, -1L to 2L)) {
                try { reader.read(Buffer().write(packet(sequence, time, direction))) { true }; fail("invalid sequence/time") }
                catch (_: IllegalArgumentException) {}
            }
            assertTrue(reader.read(Buffer().write(packet(2, Long.MIN_VALUE, direction))) { true }!!.discontinuity)
            assertFalse(reader.read(Buffer().write(packet(3, -1L, direction))) { true }!!.discontinuity)
        }
        val bytes = packet(0, 1)
        for (length in 0 until bytes.size step 13) {
            try { AudioPackets(7, 2).read(Buffer().write(bytes, 0, length)) { true }; fail("truncated frame") }
            catch (_: java.io.EOFException) {}
        }
        for (index in (0..15) + (24..27)) {
            val invalid = bytes.copyOf(); invalid[index] = (invalid[index].toInt() xor 0x80).toByte()
            try { AudioPackets(7, 2).read(Buffer().write(invalid)) { true }; fail("invalid header byte $index") }
            catch (_: IllegalArgumentException) {}
        }
        for (direction in listOf(-1, 0, 3, Int.MAX_VALUE)) {
            try { AudioPackets(7, direction); fail("invalid direction") } catch (_: IllegalArgumentException) {}
        }
        try { AudioPackets(0, 2); fail("zero generation") } catch (_: IllegalArgumentException) {}
    }
    @Test fun t719_queueBoundsPrefillOverflowDiscontinuitiesAndClock() {
        for (target in -1..210) {
            val valid = target in 20..200 && target % 10 == 0
            try { AudioPlaybackQueue(target) { 0 }; assertTrue(valid) }
            catch (_: IllegalArgumentException) { assertFalse(valid) }
        }
        var now = 0L
        val queue = AudioPlaybackQueue(20) { now }
        assertNull(queue.poll())
        queue.offer(AudioBlock(ShortArray(960) { 1 })); assertNull(queue.poll())
        queue.offer(AudioBlock(ShortArray(960) { 2 })); assertEquals(1, queue.poll()!!.samples[0].toInt())
        assertEquals(2, queue.poll()!!.samples[0].toInt()); assertNull(queue.poll())
        repeat(21) { index -> queue.offer(AudioBlock(ShortArray(960) { index.toShort() })) }
        val afterOverflow = queue.poll()!!
        assertTrue(afterOverflow.discontinuity); assertEquals(19, afterOverflow.samples[0].toInt())
        now = 201; assertNull(queue.poll())
        queue.offer(AudioBlock(ShortArray(960), true)); assertNull(queue.poll())
        queue.offer(AudioBlock(ShortArray(960))); assertTrue(queue.poll()!!.discontinuity)
        queue.clear(); assertNull(queue.poll())
        now = 200
        try { queue.poll(); fail("backwards clock") } catch (_: IllegalArgumentException) {}
        for (size in listOf(0, 1, 959, 961, 1920)) {
            try { queue.offer(AudioBlock(ShortArray(size))); fail("invalid PCM length") } catch (_: IllegalArgumentException) {}
        }
    }
}
