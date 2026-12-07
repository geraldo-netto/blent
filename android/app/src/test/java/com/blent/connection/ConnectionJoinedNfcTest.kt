package com.blent.connection

import com.blent.*
import java.util.concurrent.ConcurrentLinkedQueue
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.*
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [27, 34])
class ConnectionJoinedNfcTest {
    private class Tray : ConnectionNfcPort, NfcReaderPort {
        val invites = ConcurrentLinkedQueue<NfcEndpoint>()
        val disable = ConcurrentLinkedQueue<() -> Unit>()
        val stops = AtomicInteger()
        @Volatile var tag: ((NfcTagSource) -> Unit)? = null
        private val authorization = object : NfcAuthorization { override var allowed = true }
        private val owner = NfcReadOwner(authorization, NfcSocketSender, { _, _ -> {} }, { it() }, { disable.add(it) })
        init { owner.attach(this) }
        override fun offer(endpoint: NfcEndpoint) { invites.add(endpoint); owner.offer(endpoint) }
        override fun withdraw(endpoint: NfcEndpoint) { owner.withdraw(endpoint) }
        override fun availability() = NfcAvailability.ENABLED
        override fun enable(onTag: (NfcTagSource) -> Unit) { tag = onTag }
        override fun disable() { tag = null; stops.incrementAndGet() }
        fun stopReader() { checkNotNull(disable.poll()).invoke() }
    }

    private suspend fun await(ready: () -> Boolean) = withTimeout(7000) { while (!ready()) delay(5) }

    private suspend fun start(rig: ConnectionJoinedCameraFixture, tray: Tray): ConnectionResourceLease {
        val offer = rig.protocol.invitation(ConnectionManagement.Resource.NFC)
        rig.send(offer)
        await { rig.messages().contains(ConnectionManagement.Prepared(offer.key)) }
        assertTrue("Invitation before Commit", tray.invites.isEmpty())
        val lease = ConnectionResourceLease(rig.protocol.ticket, offer.key, 1)
        rig.commit(lease)
        await { tray.tag != null }
        assertEquals(1, tray.invites.size)
        return lease
    }

    private fun revoke(rig: ConnectionJoinedCameraFixture, lease: ConnectionResourceLease) = synchronized(rig.gate) {
        rig.send(ConnectionManagement.Revoke(lease.key, ConnectionManagement.Reason.REQUESTED))
        rig.protocol.peerClose(lease)
    }

    @Test fun t2022TagOutcomeAndAckReceiptTraverseTheAdmittedNfcChannel() = runBlocking {
        val tray = Tray()
        val rig = ConnectionJoinedCameraFixture(ConnectionManagement.CAPABILITY_MASK, tray)
        val worker = launch(Dispatchers.IO) { rig.worker.execute() }
        try {
            val lease = start(rig, tray)
            // T2071: a tablet may still be waiting beyond the local media startup budget.
            val advanced = rig.advanceClockBy(5_001)
            await { rig.actorClock() >= advanced }
            transfer(rig, tray)
            revoke(rig, lease)
            await { rig.controls.contains(ConnectionWorkerCommand.NfcConsumerRetired(lease)) }
            await { rig.messages().contains(ConnectionManagement.ResultMessage(lease.key, ConnectionManagement.Outcome.REVOKED)) }
            assertEquals(1, tray.stops.get())
            assertTrue(tray.invites.single().lifetime.retired())
        } finally { rig.worker.cancel(); worker.join(); rig.worker.retire(); rig.cleanup() }
    }

    private suspend fun transfer(rig: ConnectionJoinedCameraFixture, tray: Tray) = coroutineScope {
        val record = NfcRecord(5, byteArrayOf(), byteArrayOf(), ByteArray(65_536) { it.toByte() })
        val outcome = NfcOutcome.Read(NfcTag(byteArrayOf(2), NfcWire.NDEF_TECHNOLOGY, listOf(record)))
        val expected = NfcWire.greeting("0".repeat(64)) + NfcWire.encode(outcome)
        val send = launch(Dispatchers.IO) { checkNotNull(tray.tag).invoke { outcome } }
        await { tray.disable.isNotEmpty() }
        tray.stopReader()
        await { rig.payload(ConnectionWire.NFC).size >= expected.size }
        assertArrayEquals(expected, rig.payload(ConnectionWire.NFC))
        assertTrue(rig.feedback(byteArrayOf(NfcWire.ACK.toByte()), ConnectionWire.NFC))
        await { rig.payload(ConnectionWire.NFC).size > expected.size }
        send.join()
        assertArrayEquals(expected + NfcWire.ACK.toByte(), rig.payload(ConnectionWire.NFC))
        assertTrue(tray.invites.single().lifetime.active())
    }

    @Test fun t2022RevokeKeepsTheOriginalLeaseUntilTheReaderActuallyDisables() = runBlocking {
        val tray = Tray()
        val rig = ConnectionJoinedCameraFixture(ConnectionManagement.CAPABILITY_MASK, tray)
        val worker = launch(Dispatchers.IO) { rig.worker.execute() }
        try {
            val lease = start(rig, tray)
            val stale = checkNotNull(tray.tag)
            revoke(rig, lease)
            await { tray.disable.isNotEmpty() }
            var staleEntered = false
            stale { staleEntered = true; NfcOutcome.Refused(NfcStatus.NOT_NDEF) }
            assertFalse(staleEntered)
            assertTrue(rig.payload(ConnectionWire.NFC).isEmpty())
            assertFalse(rig.controls.contains(ConnectionWorkerCommand.NfcConsumerRetired(lease)))
            assertFalse(tray.invites.single().lifetime.retired())
            tray.stopReader()
            await { rig.controls.contains(ConnectionWorkerCommand.NfcConsumerRetired(lease)) }
            await { rig.messages().contains(ConnectionManagement.ResultMessage(lease.key, ConnectionManagement.Outcome.REVOKED)) }
            assertEquals(1, tray.stops.get())
        } finally { rig.worker.cancel(); worker.join(); rig.worker.retire(); rig.cleanup() }
    }

    @Test fun t2022LinkLossWaitsForAnAlreadyClaimedTagRead() = runBlocking {
        val tray = Tray()
        val rig = ConnectionJoinedCameraFixture(ConnectionManagement.CAPABILITY_MASK, tray)
        val worker = launch(Dispatchers.IO) { rig.worker.execute() }
        val release = CountDownLatch(1)
        try {
            val lease = start(rig, tray)
            val tag = checkNotNull(tray.tag)
            val read = launch(Dispatchers.IO) {
                tag { check(release.await(7, TimeUnit.SECONDS)); NfcOutcome.Refused(NfcStatus.EMPTY) }
            }
            await { tray.disable.isNotEmpty() }
            tray.stopReader()
            rig.loseLink()
            assertReadRetained(rig, tray, lease)
            release.countDown()
            read.join()
            await { rig.controls.contains(ConnectionWorkerCommand.NfcConsumerRetired(lease)) }
            assertTrue(tray.invites.single().lifetime.retired())
            assertTrue(rig.payload(ConnectionWire.NFC).isEmpty())
        } finally { release.countDown(); rig.worker.cancel(); worker.join(); rig.worker.retire(); rig.cleanup() }
    }

    private suspend fun assertReadRetained(rig: ConnectionJoinedCameraFixture, tray: Tray, lease: ConnectionResourceLease) {
        val lifetime = tray.invites.single().lifetime
        await { !lifetime.active() }
        assertFalse(lifetime.retired())
        assertFalse(rig.controls.contains(ConnectionWorkerCommand.NfcConsumerRetired(lease)))
        assertFalse(rig.retired())
    }
}
