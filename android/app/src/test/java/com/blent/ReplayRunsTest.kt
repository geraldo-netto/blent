package com.blent

import com.blent.benchmark.ReplayRuns
import org.junit.Assert.*
import org.junit.Test

class ReplayRunsTest {
    @Test fun t2365_recreation_cannot_resurrect_a_cancelled_worker() {
        val owners = ReplayRuns()
        val events = mutableListOf<String>()
        val first = owners.open()
        owners.offer(first) { events.add("first") }
        owners.cancel(first)
        owners.offer(first) { events.add("stale surface") }
        val second = owners.open()
        owners.offer(second) { events.add("second") }
        assertFalse(first.active.get())
        assertEquals(listOf("first"), events)
        owners.retire(first) { events.add("stale publication") }
        assertEquals(listOf("first", "second"), events)
        owners.retire(first) { events.add("duplicate completion") }
        owners.retire(second) { events.add("current publication") }
        assertEquals(listOf("first", "second", "current publication"), events)
    }
}
