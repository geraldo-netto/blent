package com.blent.connection

import org.junit.Assert.*
import org.junit.Test

class ConnectionNfcCodecTest {
    private val lease = ConnectionResourceLease(ConnectionTicket(1, ConnectionPeer.parse("ab".repeat(32))),
        ConnectionManagement.Key(ConnectionManagement.Resource.NFC, 7, 9), 4)
    private val credential = ConnectionManagement.Credential(ByteArray(32) { it.toByte() })
    private fun route(port: Int = 65535, wait: Int = 120) =
        LocalNfcRoute(lease, credential, port, ConnectionManagement.Nfc(wait))

    @Test fun t2022PrivateMetadataPreservesExactOriginalLease() {
        val original = route()
        val event = ConnectionWorkerCodec.event(ConnectionWorkerEvent.NfcRoute(original))
        val decoded = (ConnectionWorkerCodec.event(event) as ConnectionWorkerEvent.NfcRoute).route
        assertEquals(original.lease, decoded.lease)
        assertEquals(original.profile, decoded.profile)
        assertEquals(original.port, decoded.port)
        assertArrayEquals(original.credential.bytes(), decoded.credential.bytes())
        val closed = ConnectionWorkerEvent.NfcClosed(lease)
        assertEquals(closed, ConnectionWorkerCodec.event(ConnectionWorkerCodec.event(closed)))
        val retired = ConnectionWorkerCommand.NfcConsumerRetired(lease)
        assertEquals(retired, ConnectionWorkerCodec.command(ConnectionWorkerCodec.command(retired)))
        assertTrue(retired.isConsumerRetirement())
    }

    @Test fun t2022PrivateMetadataRejectsInvalidBoundsAndExtents() {
        for (port in listOf(Int.MIN_VALUE, -1, 0, 65536, Int.MAX_VALUE)) rejected { route(port) }
        for (wait in listOf(Int.MIN_VALUE, 0, 4, 121, 65535, Int.MAX_VALUE)) rejected { route(wait = wait) }
        val event = ConnectionWorkerCodec.event(ConnectionWorkerEvent.NfcRoute(route()))
        for (size in 0 until event.size) rejected { ConnectionWorkerCodec.event(event.copyOf(size)) }
        rejected { ConnectionWorkerCodec.event(event + 0.toByte()) }
        val wrongLease = lease.copy(key = lease.key.copy(resource = ConnectionManagement.Resource.CAMERA))
        rejected { ConnectionWorkerCommand.NfcConsumerRetired(wrongLease) }
        rejected { ConnectionWorkerEvent.NfcClosed(wrongLease) }
    }
    private fun rejected(operation: () -> Unit) { assertThrows(Exception::class.java) { operation() } }
}
