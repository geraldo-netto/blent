package com.blent.connection

import com.blent.NfcEndpoint
import org.junit.Assert.*
import org.junit.Test

class ConnectionNfcRelayTest {
    private class Port : ConnectionNfcPort {
        val offered = mutableListOf<NfcEndpoint>()
        val withdrawn = mutableListOf<NfcEndpoint>()
        override fun offer(endpoint: NfcEndpoint) { offered += endpoint }
        override fun withdraw(endpoint: NfcEndpoint) { withdrawn += endpoint }
    }
    private val lease = ConnectionResourceLease(ConnectionTicket(1, ConnectionPeer.parse("ab".repeat(32))),
        ConnectionManagement.Key(ConnectionManagement.Resource.NFC, 1, 1), 1)
    private val route = LocalNfcRoute(lease, ConnectionManagement.Credential(ByteArray(32)), 5000,
        ConnectionManagement.Nfc(30))

    @Test fun t2022StaleClosuresAndUnsettledRowsCannotReleaseAnOriginalInvitation() {
        val port = Port()
        val relay = ConnectionNfcRelay(port) {}
        relay.admit(route, visible = true)
        val endpoint = port.offered.single()
        assertTrue(endpoint.lifetime.begin())
        relay.close(lease.copy(owner = 2))
        assertTrue(endpoint.lifetime.active())
        relay.close(lease)
        assertSame(endpoint, port.withdrawn.single())
        assertNull(relay.takeRetired())
        assertThrows(IllegalStateException::class.java) { relay.admit(route, visible = true) }
        endpoint.lifetime.complete()
        assertEquals(lease, relay.takeRetired())
        assertNull(relay.takeRetired())
        assertTrue(relay.retired())
    }

    @Test fun t2022UnavailableForegroundHandoffCanRetireWithoutPublishingAnInvitation() {
        val port = Port()
        val relay = ConnectionNfcRelay(port) {}
        relay.admit(route, visible = false)
        assertTrue(port.offered.isEmpty())
        assertNull(relay.takeRetired())
        relay.close()
        assertEquals(lease, relay.takeRetired())
        assertTrue(port.withdrawn.isEmpty())
        assertTrue(relay.retired())
    }
}
