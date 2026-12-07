package com.blent

import java.io.IOException
import java.net.Socket
import org.junit.Assert.*
import org.junit.Test

class NfcRequestLifetimeTest {
    private class ProbeSocket(private var failures: Int = 0) : Socket() {
        var attempts = 0
        override fun close() {
            attempts++
            if (failures > 0) { failures--; throw IOException("fixture close failed") }
            super.close()
        }
    }

    @Test fun t2022CutoffWaitsForEveryOriginalReaderAndWorkerBorrow() {
        var settlements = 0
        val lifetime = NfcRequestLifetime { settlements++ }
        assertTrue(lifetime.begin())
        assertTrue(lifetime.begin())
        assertThrows(IllegalStateException::class.java) { lifetime.begin() }
        lifetime.close()
        assertFalse(lifetime.begin())
        lifetime.complete()
        assertEquals(0, settlements)
        lifetime.complete()
        assertEquals(1, settlements)
        assertThrows(IllegalStateException::class.java) { lifetime.complete() }
        lifetime.close()
        assertEquals(1, settlements)
    }

    @Test fun t2022ForeignSocketReleaseAndFailedCloseCannotRetireTheOriginal() {
        var settlements = 0
        val lifetime = NfcRequestLifetime { settlements++ }
        ProbeSocket(failures = 1).use { original ->
            ProbeSocket().use { foreign ->
                assertTrue(lifetime.own(original))
                assertThrows(IllegalStateException::class.java) { lifetime.own(foreign) }
                lifetime.release(foreign)
                assertEquals(0, original.attempts)
                lifetime.close()
                assertFalse(lifetime.own(foreign))
                assertFalse(lifetime.retired())
                assertEquals(0, settlements)
                lifetime.release(original)
                assertTrue(original.isClosed)
                assertTrue(lifetime.retired())
                assertEquals(1, settlements)
            }
        }
    }
}
