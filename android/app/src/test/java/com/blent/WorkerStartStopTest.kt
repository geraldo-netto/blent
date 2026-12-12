package com.blent

import android.os.Binder
import java.util.ArrayDeque
import kotlin.coroutines.CoroutineContext
import kotlinx.coroutines.*
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [27, 34])
class WorkerStartStopTest {
    private class QueuedDispatcher : CoroutineDispatcher() {
        private val queued = ArrayDeque<Runnable>()
        override fun dispatch(context: CoroutineContext, block: Runnable) { queued.add(block) }
        fun drain() { while (queued.isNotEmpty()) queued.removeFirst().run() }
    }

    @Test fun t2447StopBeforeDispatchReleasesAdmissionAndReportsOneTerminalOutcome() {
        WorkerServiceMode.entries.forEach(::stopBeforeDispatch)
    }

    private fun stopBeforeDispatch(mode: WorkerServiceMode) {
        val dispatcher = QueuedDispatcher()
        var releases = 0
        var terminals = 0
        var settlements = 0
        var creations = 0
        val owner = WorkerServiceLifetime<LifecycleRun>(mode, {}, { terminals++ }, settled = { settlements++ }, dispatcher = dispatcher)
        try {
            assertTrue(owner.admit())
            owner.start(Binder(), {}, { creations++; error("T2447 pre-start Stop must bypass creation") }, { releases++ })
            owner.stop()
            owner.stop()
            dispatcher.drain()
            assertEquals("T2447 release after pre-start Stop in $mode", 1, releases)
            assertEquals(1, terminals)
            assertEquals(1, settlements)
            assertEquals(0, creations)
        } finally { owner.destroy {}; dispatcher.drain() }
    }
}
