package com.blent.connection

import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [27, 34])
class ConnectionJoinedCameraFixtureTest {
    @Test fun t1246FixtureClockRemainsAvailableBeyondAnArbitraryElapsedRuntime() {
        val rig = ConnectionJoinedCameraFixture()
        try {
            org.robolectric.util.ReflectionHelpers.setField(rig, "origin", System.nanoTime() - 20_000_000_000L)
            val first = org.robolectric.util.ReflectionHelpers.callInstanceMethod<Long>(rig, "clock")
            val next = org.robolectric.util.ReflectionHelpers.callInstanceMethod<Long>(rig, "clock")
            assertTrue("T1246 fixture clock truncated progressing work", first >= 20_000)
            assertTrue(next >= first)
            assertEquals(0, rig.opened.get())
        } finally { rig.cleanup() }
    }

    @Test fun t1004HostOfferCannotMutateTabletBetweenActorTurns() {
        for (resource in ConnectionManagement.Resource.entries) {
            val rig = ConnectionJoinedCameraFixture(ConnectionManagement.CAPABILITY_MASK)
            try {
                rig.send(rig.protocol.invitation(resource))
                assertNull("T1004 host input bypassed actor advancement", rig.protocol.tablet.nextEvent())
                synchronized(rig.gate) { rig.protocol.pump() }
                val offered = rig.protocol.tablet.nextEvent() as ConnectionSessionEvent.Offered
                assertEquals(resource, offered.lease.key.resource)
                assertEquals(0, rig.opened.get())
            } finally { rig.cleanup() }
        }
    }

    @Test fun t1004HostCommitCannotHideOfferBeforeActorAdmitsLocalResource() {
        for (resource in ConnectionManagement.Resource.entries) {
            val rig = ConnectionJoinedCameraFixture(ConnectionManagement.CAPABILITY_MASK)
            try {
                val lease = rig.protocol.offered(resource)
                rig.protocol.tablet.prepared(lease, 0); rig.protocol.pump()
                assertFalse(rig.protocol.tablet.current(lease))
                rig.commit(lease)
                assertFalse("T1004 Commit bypassed actor/resource advancement", rig.protocol.tablet.current(lease))
                assertNull(rig.protocol.tablet.nextEvent())
                synchronized(rig.gate) { rig.protocol.pump() }
                assertTrue(rig.protocol.tablet.current(lease))
                assertEquals(ConnectionSessionEvent.State(lease, ConnectionResourceState.ADMITTED), rig.protocol.tablet.nextEvent())
                assertEquals(0, rig.opened.get())
            } finally { rig.cleanup() }
        }
    }
}
