package com.blent.connection

import com.blent.connection.ConnectionManagement.Resource
import org.junit.Assert.*
import org.junit.Test

class ConnectionDirectReadTest {
    private val channel = ConnectionWire.CAMERA

    private class Link {
        val rig = TabletSessionRig()
        val lease = rig.admit(Resource.CAMERA)
        val io = RunnerIo()
        val runner = ConnectionSessionRunner(rig.tablet, io)

        init { runner.advance(1) }

        fun fill(input: ByteArray): ConnectionBuffer {
            val request = io.read()
            val loan = request.loan
            check(input.size <= loan.length)
            input.copyInto(loan.bytes, loan.offset)
            io.complete(request, input.size)
            runner.advance(2)
            assertNull(runner.failure())
            return loan
        }

        fun begin(size: Int) {
            assertTrue(rig.host.offer(ConnectionWire.CAMERA, ByteArray(size)))
            val frame = checkNotNull(rig.host.next())
            val header = ByteArray(ConnectionWire.HEADER_BYTES)
            ConnectionWire.encode(frame.header, header)
            fill(header)
            rig.host.finish(true)
        }
    }

    @Test fun t2491OnlyTheCompleteReadBecomesTheConsumerLoan() {
        val link = Link()
        link.begin(47)
        val first = link.fill(ByteArray(16) { 3 })
        assertNull(link.rig.tablet.read(link.lease, channel, 47))
        val last = link.fill(ByteArray(31) { 5 })
        val read = checkNotNull(link.rig.tablet.read(link.lease, channel, 47))
        assertSame(first.bytes, read.bytes)
        assertSame(last.bytes, read.bytes)
        assertEquals(first.offset, read.offset)
        assertEquals(read.offset + 16, last.offset)
        assertArrayEquals(ByteArray(16) { 3 } + ByteArray(31) { 5 },
            read.bytes.copyOfRange(read.offset, read.offset + read.length))
        link.rig.tablet.consumed(link.lease, channel, read)
    }

    private fun wrapped(): Link {
        val link = Link()
        link.begin(4080)
        link.fill(ByteArray(4080) { 7 })
        val read = checkNotNull(link.rig.tablet.read(link.lease, channel, 4096))
        link.rig.tablet.consumed(link.lease, channel, read)
        link.rig.pump()
        link.begin(47)
        assertEquals(16, link.io.read().loan.length)
        return link
    }

    @Test fun t2491SplitReservationPublishesBothSpansOnlyAfterFinalByte() {
        val link = wrapped()
        val end = link.fill(ByteArray(16) { 4 })
        assertNull(link.rig.tablet.read(link.lease, channel, 47))
        val start = link.fill(ByteArray(31) { 6 })
        val first = checkNotNull(link.rig.tablet.read(link.lease, channel, 47))
        assertSame(end.bytes, first.bytes)
        assertEquals(4080, first.offset)
        assertEquals(16, first.length)
        link.rig.tablet.consumed(link.lease, channel, first)
        val second = checkNotNull(link.rig.tablet.read(link.lease, channel, 47))
        assertSame(start.bytes, second.bytes)
        assertEquals(0, second.offset)
        assertEquals(31, second.length)
        link.rig.tablet.consumed(link.lease, channel, second)
        assertNull(link.rig.tablet.read(link.lease, channel, 47))
    }

    @Test fun t2491CancelInEitherSpanRetainsOnlyTheOriginalNativeLoan() {
        for (split in listOf(false, true)) {
            val link = wrapped()
            if (split) link.fill(ByteArray(16))
            val pending = link.io.read()
            link.rig.tablet.cancel(link.lease, ConnectionManagement.Reason.REQUESTED)
            link.rig.tablet.nativeRetired(link.lease)
            link.fill(ByteArray(pending.loan.length) { 8 })
            if (!split) link.fill(ByteArray(31))
            assertFalse(link.rig.tablet.current(link.lease))
            assertFalse(link.rig.events().any { it is ConnectionSessionEvent.Readable })
        }
    }

    @Test fun t2491LateCompletionAndReadFailureDoNotPublish() {
        for (cancel in listOf(false, true)) {
            val link = wrapped()
            link.fill(ByteArray(16))
            val pending = link.io.read()
            if (cancel) link.runner.stop(2)
            link.io.complete(pending, 0, java.io.IOException())
            link.runner.advance(3)
            assertFalse(link.runner.retired())
            assertEquals(cancel, link.runner.failure() == null)
            link.io.gone = true
            link.runner.advance(4)
            assertTrue(link.runner.retired())
            assertFalse(link.rig.tablet.current(link.lease))
        }
    }

    @Test fun t2491ReinstallRejectsPreviousReservationAndAliasing() {
        val buffers = ConnectionChannelBuffers(64)
        val header = ConnectionWire.Header(ConnectionWire.DATA, channel, 1, 1, 0, 40, 0)
        buffers.install(Resource.CAMERA)
        val old = buffers.reserve(header)
        assertThrows(IllegalStateException::class.java) { buffers.reserve(header) }
        assertThrows(IllegalStateException::class.java) { buffers.push(channel, byteArrayOf(1)) }
        assertThrows(IllegalArgumentException::class.java) { old.window(40) }
        buffers.retire(Resource.CAMERA)
        buffers.install(Resource.CAMERA)
        val next = buffers.reserve(header.copy(generation = 2))
        assertNotSame(old.window(0).bytes, next.window(0).bytes)
        assertThrows(IllegalArgumentException::class.java) { buffers.commit(old) }
        assertFalse(buffers.readable(channel))
    }
}
