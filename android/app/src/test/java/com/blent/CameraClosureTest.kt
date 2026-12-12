package com.blent

import java.util.concurrent.*
import java.util.concurrent.atomic.AtomicInteger
import org.junit.Assert.*
import org.junit.Test

class CameraClosureTest {
    @Test fun t1462_onlyOriginalIdentityCanRetireAllWaitingClosers() {
        val entered = CountDownLatch(1)
        val calls = AtomicInteger()
        val closure = CameraClosure<Any> { calls.incrementAndGet(); entered.countDown() }
        val original = Any()
        val foreign = Any()
        closure.bind(original)
        closure.bind(original)
        assertThrows(IllegalStateException::class.java) { closure.bind(foreign) }
        assertThrows(IllegalStateException::class.java) { closure.close(foreign) }
        closure.completed(foreign)
        val executor = Executors.newFixedThreadPool(2)
        val first = executor.submit { closure.close(original) }
        val second = executor.submit { closure.close(original) }
        try {
            assertTrue(entered.await(5, TimeUnit.SECONDS))
            assertThrows(TimeoutException::class.java) { first.get(100, TimeUnit.MILLISECONDS) }
            assertThrows(TimeoutException::class.java) { second.get(100, TimeUnit.MILLISECONDS) }
            closure.completed(original)
            first.get(5, TimeUnit.SECONDS); second.get(5, TimeUnit.SECONDS)
            closure.completed(original)
            closure.close(original)
            assertEquals(1, calls.get())
        } finally { closure.completed(original); executor.shutdown(); executor.awaitTermination(5, TimeUnit.SECONDS) }
    }

    @Test fun t1462_closeFailureDoesNotFabricateRetirementOrRepeatNativeRequest() {
        val original = Any()
        val calls = AtomicInteger()
        val entered = CountDownLatch(1)
        val closure = CameraClosure<Any> {
            calls.incrementAndGet()
            entered.countDown()
            error("native close failed")
        }
        closure.bind(original)
        val executor = Executors.newSingleThreadExecutor()
        try {
            val result = executor.submit<Throwable> {
                assertThrows(IllegalStateException::class.java) { closure.close(original) }
            }
            assertTrue(entered.await(5, TimeUnit.SECONDS))
            closure.completed(original)
            assertEquals("native close failed", result.get(5, TimeUnit.SECONDS).message)
            closure.close(original)
            assertEquals(1, calls.get())
        } finally {
            closure.completed(original)
            executor.shutdown()
            assertTrue(executor.awaitTermination(5, TimeUnit.SECONDS))
        }
    }

    @Test fun t2415_failedCloseWaitsForOriginalDeviceBeforeDependentDestruction() {
        val failure = IllegalStateException("native close failed")
        val result = retireAfterFence { throw failure }
        assertSame(failure, result.failure)
    }

    @Test fun t2415_interruptionCannotReleaseCameraDependentsBeforeOnClosed() {
        val result = retireAfterFence { Thread.currentThread().interrupt() }
        assertTrue("lost original worker interrupt", result.interrupted)
        assertNull(result.failure)
    }

    private data class Outcome(val failure: Throwable?, val interrupted: Boolean)

    private fun retireAfterFence(request: () -> Unit): Outcome {
        val original = Any()
        val entered = CountDownLatch(1)
        val requests = AtomicInteger()
        val closure = CameraClosure<Any> {
            requests.incrementAndGet()
            entered.countDown()
            request()
        }
        closure.bind(original)
        val owner = CameraResources()
        val releases = CopyOnWriteArrayList<String>()
        owner.own { releases.add("codec") }
        owner.own { releases.add("surface") }
        owner.own { closure.close(original) }
        val executor = Executors.newSingleThreadExecutor()
        val retirement = executor.submit<Outcome> {
            val failure = runCatching { owner.close() }.exceptionOrNull()
            Outcome(failure, Thread.interrupted())
        }
        try {
            assertTrue(entered.await(5, TimeUnit.SECONDS))
            closure.completed(Any())
            assertThrows(TimeoutException::class.java) { retirement.get(100, TimeUnit.MILLISECONDS) }
            assertTrue(releases.isEmpty())
            closure.completed(original)
            val result = retirement.get(5, TimeUnit.SECONDS)
            closure.completed(original)
            closure.close(original)
            assertSame(result.failure, runCatching { owner.close() }.exceptionOrNull())
            assertEquals(1, requests.get())
            assertEquals(listOf("surface", "codec"), releases)
            return result
        } finally {
            closure.completed(original)
            executor.shutdown()
            assertTrue(executor.awaitTermination(5, TimeUnit.SECONDS))
        }
    }
}
