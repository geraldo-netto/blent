package com.blent

import kotlinx.coroutines.*
import org.junit.Assert.*
import org.junit.Test

class MediaRunLaneTest {
    @Test fun t2203FailedBackgroundStopKeepsOriginalTokenUntilRetry() {
        val scope = CoroutineScope(Dispatchers.Unconfined)
        var blockStop = true
        var original: String? = null
        val statuses = mutableListOf<String>()
        val lane = MediaRunLane(scope, 0, "Test", { run ->
            check(run != null || !blockStop) { "stop failed" }
            if (run != null) original = run
        }, statuses::add)
        try {
            lane.startBackground()
            lane.stopBackground()
            assertTrue(lane.ownsBackground(original))
            assertEquals(listOf("Background cleanup incomplete: stop failed"), statuses)
            assertThrows(IllegalStateException::class.java) { lane.acquire() }
            blockStop = false
            lane.stopBackground()
            assertFalse(lane.ownsBackground(original))
            assertEquals(1L, lane.acquire())
        } finally { scope.cancel() }
    }

    @Test fun t2203ReplaceableStatusFailureDoesNotOwnResourceRetirement() = runBlocking {
        val scope = CoroutineScope(coroutineContext + SupervisorJob())
        val statuses = mutableListOf<String>()
        val recovered = CompletableDeferred<Unit>()
        val next = CompletableDeferred<Unit>()
        val retired = CompletableDeferred<Unit>()
        val status: (String) -> Unit = { text ->
            check(text != "bad status") { "observer failed" }
            statuses.add(text)
            if (text == "next status") next.complete(Unit) else recovered.complete(Unit)
        }
        val lane = MediaRunLane(scope, 0, "Test", {}, status)
        try {
            lane.replace(lane.acquire(), null, { true }, { report ->
                object : LifecycleRun {
                    override suspend fun execute() {
                        report("bad status")
                        recovered.await()
                        report("next status")
                        next.await()
                    }
                    override fun cancel() = Unit
                    override suspend fun retire() { retired.complete(Unit) }
                }
            }, status, { assertNull(it) })
            withTimeout(2_000) { retired.await() }
            assertEquals(listOf("Status update failed: observer failed", "next status"), statuses)
        } finally { scope.cancel() }
    }
}
