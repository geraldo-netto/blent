package com.blent

import java.util.concurrent.CountDownLatch
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.concurrent.thread
import kotlinx.coroutines.delay
import kotlinx.coroutines.runBlocking
import org.junit.Assert.*
import org.junit.Test

class CameraRenderLaneTest {
    @Test fun t1855SameThreadAcrossSuspensionAndOriginalThreadRetiresOnFailure() {
        lateinit var original: Thread
        val failure = runCatching {
            runBlocking {
                cameraRenderLane {
                    original = Thread.currentThread()
                    delay(1)
                    assertSame(original, Thread.currentThread())
                    throw IllegalArgumentException("capture failed")
                }
            }
        }
        assertEquals("capture failed", failure.exceptionOrNull()?.message)
        assertFalse(original.isAlive)
        assertEquals(42, runBlocking { cameraRenderLane { 42 } })
    }

    @Test fun t1855InterruptedSponsorStillWaitsForOriginalThread() {
        val release = CountDownLatch(1)
        val worker = thread { release.await() }
        val restored = AtomicBoolean(false)
        val sponsor = thread {
            Thread.currentThread().interrupt()
            joinRenderThread(worker)
            restored.set(Thread.currentThread().isInterrupted)
        }
        try {
            while (sponsor.state != Thread.State.WAITING && sponsor.isAlive) Thread.yield()
            assertTrue(worker.isAlive)
            assertTrue(sponsor.isAlive)
        } finally {
            release.countDown()
            sponsor.join()
        }
        assertTrue(restored.get())
        assertFalse(worker.isAlive)
    }
}
