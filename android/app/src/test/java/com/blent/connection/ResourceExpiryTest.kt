package com.blent.connection

import com.blent.connection.ConnectionManagement.Key
import com.blent.connection.ConnectionManagement.Resource
import org.junit.Assert.*
import org.junit.Test

class ResourceExpiryTest {
    @Test fun t2088EveryExpiredResourceRetainsItsOriginalLease() {
        val ticket = ConnectionTicket(1, ConnectionPeer.parse("ab".repeat(32)))
        val tablet = ConnectionResources(ticket)
        val leases = Resource.entries.map { resource ->
            tablet.offer(Key(resource, 1, 1), resource.wire.toLong(), 0, 10)
        }
        assertTrue(tablet.expire(9).all { it == null })
        assertEquals(leases, tablet.expire(10).toList())
        assertTrue(tablet.expire(11).all { it == null })
    }
}
