package com.blent

import android.graphics.SurfaceTexture
import android.view.Surface
import android.view.SurfaceHolder
import android.view.SurfaceView
import kotlinx.coroutines.*
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import java.lang.reflect.Proxy
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [27, 34])
class RemoteDisplayTest {
    @Test fun t1561RetryBackoffCapsResetsOnFramesAndCannotOutliveItsClient() = runBlocking {
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
        val texture = SurfaceTexture(0)
        val surface = Surface(texture)
        val waits = kotlinx.coroutines.channels.Channel<Long>(1)
        val resume = kotlinx.coroutines.channels.Channel<Unit>(1)
        val count = java.util.concurrent.atomic.AtomicInteger()
        val owner = DisplayWorkerOwner(scope)
        val receiver = RemoteDisplay(RuntimeEnvironment.getApplication(), scope, workers = owner,
            retryWait = { wait -> waits.send(wait); resume.receive() }) { _, _, report ->
            val ordinal = count.incrementAndGet()
            object : LifecycleRun {
                override suspend fun execute() {
                    if (ordinal == 9) report(WorkerEvent.Display(true, 30f, 1f, null, null, DecoderDiagnostics()))
                    error("worker lost")
                }
                override fun cancel() {}
                override suspend fun retire() {}
            }
        }
        try {
            receiver.token = "a".repeat(64); receiver.setSurface(view(surface)); receiver.start()
            for (expected in listOf(500L, 1000L, 2000L, 4000L, 8000L, 16000L, 30000L, 30000L)) {
                assertEquals(expected, withTimeout(3000) { waits.receive() })
                resume.send(Unit)
            }
            assertEquals(500L, withTimeout(3000) { waits.receive() })
            owner.open() // A different Activity has replaced this client's authority.
            resume.send(Unit)
            yield()
            assertEquals(9, count.get())
            assertTrue(waits.tryReceive().isFailure)
        } finally {
            receiver.stop(); scope.coroutineContext[Job]!!.cancelAndJoin()
            waits.close(); resume.close(); surface.release(); texture.release()
        }
    }

    @Test fun t1561UnexpectedExitRetriesOnlyAfterOriginalRetirementAndStopsOnCutoff() = runBlocking {
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
        val texture = SurfaceTexture(0)
        val surface = Surface(texture)
        val retired = CompletableDeferred<Unit>()
        val count = java.util.concurrent.atomic.AtomicInteger()
        val owner = DisplayWorkerOwner(scope)
        val receiver = RemoteDisplay(RuntimeEnvironment.getApplication(), scope, workers = owner) { _, _, _ ->
            val first = count.incrementAndGet() == 1
            object : LifecycleRun {
                override suspend fun execute() { if (first) error("worker lost") else awaitCancellation() }
                override fun cancel() {}
                override suspend fun retire() { retired.await() }
            }
        }
        try {
            receiver.token = "a".repeat(64); receiver.setSurface(view(surface)); receiver.start()
            delay(700)
            assertEquals("T1561 retry bypassed original retirement", 1, count.get())
            retired.complete(Unit)
            withTimeout(3000) { while (count.get() != 2) delay(5) }
            receiver.stop()
            delay(700)
            assertEquals("T1561 stop admitted another display worker", 2, count.get())
        } finally {
            retired.complete(Unit); receiver.stop()
            scope.coroutineContext[Job]!!.cancelAndJoin()
            surface.release(); texture.release()
        }
    }

    private fun view(surface: Surface) = object : SurfaceView(RuntimeEnvironment.getApplication()) {
        override fun getHolder(): SurfaceHolder = Proxy.newProxyInstance(SurfaceHolder::class.java.classLoader,
            arrayOf(SurfaceHolder::class.java)) { _, method, _ -> if (method.name == "getSurface") surface else null } as SurfaceHolder
    }
    @Test fun t856DefaultPresentationSelectsTheAdbAdapterWithoutStartingMedia() {
        val receiver = RemoteDisplay(RuntimeEnvironment.getApplication())
        assertEquals(AdbDisplayRoutes.create(), receiver.routes)
        assertNull(receiver.token)
        receiver.stop()
    }
    @Test fun t856RouteBundleCrossesWorkerBoundaryAndRetiresOldReceipts() = runBlocking {
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
        val requests = mutableListOf<MediaTask.Display>()
        val callbacks = mutableListOf<(WorkerEvent) -> Unit>()
        val retirement = CompletableDeferred<Unit>()
        val surface = Surface(SurfaceTexture(0))
        val receiver = RemoteDisplay(RuntimeEnvironment.getApplication(), scope) { task, _, report ->
            requests.add(task); callbacks.add(report)
            object : LifecycleRun {
                override suspend fun execute() = awaitCancellation()
                override fun cancel() {}
                override suspend fun retire() { retirement.await() }
            }
        }
        try {
            val selected = DisplayRoutes(2, "a".repeat(64), 12001, 12002)
            receiver.routes = selected; receiver.setSurface(view(surface)); receiver.start()
            assertEquals(selected, requests.single().routes); assertEquals(selected, receiver.routes)
            assertEquals(selected.token, receiver.token)
            receiver.routes = selected; assertEquals(1, requests.size)
            val receipts = mutableListOf<RenderAcknowledgement>()
            receiver.onFrameRendered = { receipts.add(it) }
            callbacks[0](WorkerEvent.Rendered(1, 2, null)); assertTrue(receipts.single().current())
            receiver.routes = selected.copy(revision = 3, videoPort = 13001, controlPort = 13002)
            assertFalse(receipts.single().current()); assertEquals(1, requests.size)
            assertThrows(IllegalArgumentException::class.java) { receiver.routes = selected }
            receiver.routes = null; receiver.routes = null; receiver.token = selected.token
            assertNull(receiver.routes); assertNull(receiver.token)
            retirement.complete(Unit)
            val resumed = selected.copy(revision = 4)
            receiver.routes = resumed
            withTimeout(2000) { while (requests.size < 2) delay(1) }
            assertEquals(resumed, requests.last().routes)
            callbacks[0](WorkerEvent.Rendered(2, 3, null)); assertEquals(1, receipts.size)
        } finally { retirement.complete(Unit); receiver.stop(); scope.cancel(); surface.release() }
    }
    @Test fun t809_surfaceFormatStopAndStaleFramesKeepOneOwnedGeneration() = runBlocking {
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
        val callbacks = mutableListOf<(WorkerEvent) -> Unit>()
        val requests = mutableListOf<MediaTask.Display>()
        val retirement = CompletableDeferred<Unit>()
        val surface = Surface(SurfaceTexture(0))
        val receiver = RemoteDisplay(RuntimeEnvironment.getApplication(), scope) { task, _, report ->
            requests.add(task); callbacks.add(report)
            object : LifecycleRun {
                override suspend fun execute() = awaitCancellation()
                override fun cancel() {}
                override suspend fun retire() { retirement.await() }
            }
        }
        try {
            var connected = 0; var disconnected = 0
            receiver.observeConnection({ connected++ }, { disconnected++ })
            receiver.start(); assertTrue(requests.isEmpty())
            receiver.setSurface(view(surface)); assertTrue(requests.isEmpty())
            receiver.token = "a".repeat(64)
            receiver.stop(); receiver.start(); receiver.start()
            assertEquals(1, requests.size)
            val sameView = view(surface)
            receiver.setSurface(sameView); assertEquals(1, requests.size)
            val receipts = mutableListOf<RenderAcknowledgement>()
            receiver.onFrameRendered = { receipts.add(it) }
            callbacks[0](WorkerEvent.Rendered(7, 50, "fixture"))
            assertTrue(receipts.single().current())
            callbacks[0](WorkerEvent.Display(true, 30f, 2f, "startup", "retire", DecoderDiagnostics(watchdogFallback = true)))
            assertEquals(1, connected); assertEquals(30f, receiver.getFps()); assertEquals(2f, receiver.getMbps())
            receiver.observeConnection({ connected++ }, { disconnected++ }); assertEquals(2, connected)
            receiver.streamFps = 999; assertEquals(60, receiver.streamFps)
            receiver.streamFps = 30
            assertFalse(receipts.single().current())
            repeat(100) { receiver.setStreamFormat(DecoderFormat("video/avc", 640 + it, 480, 30)) }
            assertEquals("T809 replacements bypass held retirement", 1, requests.size)
            callbacks[0](WorkerEvent.Rendered(8, 50, null)); assertEquals(1, receipts.size)
            callbacks[0](WorkerEvent.Display(true, 100f, 100f, null, null, DecoderDiagnostics()))
            assertEquals(0f, receiver.getFps())
            retirement.complete(Unit)
            withTimeout(1000) { while (requests.size != 2) delay(1) }
            assertEquals(739, requests.last().format.width)
            callbacks.last()(WorkerEvent.Status("ignored"))
            callbacks.last()(WorkerEvent.Display(false, 1f, 1f, null, null, DecoderDiagnostics()))
            receiver.mimeType = "video/hevc"; assertEquals("video/hevc", receiver.mimeType)
            receiver.onSurfaceDestroyed()
            val count = requests.size
            receiver.stop(); receiver.start(); assertEquals(count, requests.size)
            receiver.stop()
            assertTrue(disconnected > 0)
        } finally { retirement.complete(Unit); receiver.stop(); scope.cancel(); surface.release() }
    }
    @Test fun t809_workerFailureAndFailedRetirementRemainVisible() = runBlocking {
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
        val surface = Surface(SurfaceTexture(0))
        val receiver = RemoteDisplay(RuntimeEnvironment.getApplication(), scope) { _, _, _ -> object : LifecycleRun {
            override suspend fun execute() { error("worker failed") }
            override fun cancel() {}
            override suspend fun retire() { error("exit unconfirmed") }
        } }
        try {
            receiver.token = "a".repeat(64); receiver.setSurface(view(surface)); receiver.start()
            assertEquals("worker failed", receiver.startupStatus.value)
            assertTrue(receiver.retirementStatus.value!!.contains("exit unconfirmed"))
            receiver.stop(); receiver.start()
            assertTrue(receiver.startupStatus.value!!.contains("exit unconfirmed"))
        } finally { receiver.stop(); scope.cancel(); surface.release() }
    }
    @Test fun t809_completedWorkerInvalidatesReceiptsAndAllowsExplicitRestart() = runBlocking {
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
        val surface = Surface(SurfaceTexture(0))
        val done = CompletableDeferred<Unit>()
        val callbacks = mutableListOf<(WorkerEvent) -> Unit>()
        val receiver = RemoteDisplay(RuntimeEnvironment.getApplication(), scope) { _, _, report ->
            callbacks.add(report)
            object : LifecycleRun {
                override suspend fun execute() { done.await() }
                override fun cancel() {}
                override suspend fun retire() {}
            }
        }
        try {
            var receipt: RenderAcknowledgement? = null
            receiver.onFrameRendered = { receipt = it }
            receiver.token = "a".repeat(64); receiver.setSurface(view(surface)); receiver.start()
            callbacks.single()(WorkerEvent.Rendered(1, 1, null))
            assertTrue(receipt!!.current())
            done.complete(Unit)
            assertFalse("T809 dead worker receipt remains current", receipt!!.current())
            callbacks.single()(WorkerEvent.Display(true, 30f, 1f, null, null, DecoderDiagnostics()))
            assertEquals(0f, receiver.getFps())
            receiver.start()
            assertEquals("T809 explicit restart ignored after worker exit", 2, callbacks.size)
        } finally { receiver.stop(); scope.cancel(); surface.release() }
    }
    @Test fun t809_defaultConnectionCallbackAndFailedStatusAreContained() = runBlocking {
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
        val surface = Surface(SurfaceTexture(0))
        lateinit var publish: (WorkerEvent) -> Unit
        val receiver = RemoteDisplay(RuntimeEnvironment.getApplication(), scope) { _, _, events ->
            publish = events
            object : LifecycleRun {
                override suspend fun execute() = awaitCancellation()
                override fun cancel() {}
                override suspend fun retire() {}
            }
        }
        try {
            receiver.token = "a".repeat(64); receiver.setSurface(view(surface)); receiver.start()
            publish(WorkerEvent.Display(true, 30f, 1f, null, null, DecoderDiagnostics()))
            assertEquals(30f, receiver.getFps())
            receiver.observeConnection({}, { error("callback failed") })
            publish(WorkerEvent.Display(false, 0f, 0f, null, null, DecoderDiagnostics()))
            assertEquals("Display status update failed: callback failed", receiver.startupStatus.value)
            receiver.observeConnection({}, {})
        } finally { receiver.stop(); scope.cancel(); surface.release() }
    }
    @Test fun t809_localDisplayAdapterStopsNormallyAndNeverStartsAfterCancel() = runBlocking {
        val receiver = VideoReceiver { error("No native socket expected without Surface") }
        val events = mutableListOf<WorkerEvent>()
        val run = DisplayWorkerRun(receiver, events::add)
        val job = launch(start = CoroutineStart.UNDISPATCHED) { run.execute() }
        assertTrue(events.any { it is WorkerEvent.Display })
        receiver.onConnected?.invoke()
        receiver.onDisconnected?.invoke()
        receiver.onFrameRendered?.invoke(RenderAcknowledgement(1, 5) { true })
        receiver.onFrameRendered?.invoke(RenderAcknowledgement(2, 5) { false })
        assertEquals(1, events.filterIsInstance<WorkerEvent.Rendered>().size)
        run.cancel(); withTimeout(1000) { job.join() }; run.retire()
        val stopped = DisplayWorkerRun(VideoReceiver(), { error("Cancelled worker restarted") })
        stopped.cancel(); stopped.execute(); stopped.retire()
        val surface = Surface(SurfaceTexture(0))
        try {
            val native = LocalMediaRuns.create(RuntimeEnvironment.getApplication(), MediaTask.Display(AdbDisplayRoutes.create("a".repeat(64)), DecoderFormat("video/avc", 640, 480, 30)), surface, {})
            native.cancel(); native.retire()
        } finally { surface.release() }
    }

    @Test fun t2740_periodicDisplaySnapshotCannotOvertakeConnectionTransition() = runBlocking {
        val receiver = VideoReceiver { error("No physical socket expected") }
        val reports = CopyOnWriteArrayList<Boolean>()
        val number = AtomicInteger()
        val periodicEntered = CountDownLatch(1)
        val releasePeriodic = CountDownLatch(1)
        val run = DisplayWorkerRun(receiver) { event ->
            if (event is WorkerEvent.Display) {
                if (number.incrementAndGet() == 2) {
                    periodicEntered.countDown()
                    check(releasePeriodic.await(5, TimeUnit.SECONDS))
                }
                reports.add(event.connected)
            }
        }
        val job = launch(Dispatchers.Default) { run.execute() }
        val connect = Thread { receiver.onConnected!!.invoke() }
        try {
            assertTrue(periodicEntered.await(5, TimeUnit.SECONDS))
            connect.start()
            withTimeout(3000) {
                while (connect.isAlive && connect.state != Thread.State.BLOCKED) yield()
            }
            releasePeriodic.countDown()
            connect.join(3000)
            assertFalse(connect.isAlive)
            withTimeout(3000) { while (reports.size < 3) yield() }
            assertEquals(listOf(false, false, true), reports.take(3))
        } finally {
            releasePeriodic.countDown()
            connect.join(3000)
            run.cancel()
            job.join()
            run.retire()
        }
    }

    @Test fun t2121PacingChangeWaitsForOriginalDisplayWorker() = runBlocking {
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
        val texture = SurfaceTexture(0)
        val surface = Surface(texture)
        val requests = mutableListOf<MediaTask.Display>()
        val retired = CompletableDeferred<Unit>()
        val receiver = RemoteDisplay(RuntimeEnvironment.getApplication(), scope) { task, _, _ ->
            requests.add(task)
            object : LifecycleRun {
                override suspend fun execute() = awaitCancellation()
                override fun cancel() {}
                override suspend fun retire() { retired.await() }
            }
        }
        try {
            receiver.token = "a".repeat(64)
            receiver.setSurface(view(surface))
            receiver.start()
            assertTrue(requests.single().smoothVideo)
            receiver.smoothVideo = false
            receiver.smoothVideo = false
            assertEquals(1, requests.size)
            retired.complete(Unit)
            withTimeout(2000) { while (requests.size < 2) delay(1) }
            assertEquals(requests.first().copy(smoothVideo = false), requests.last())
        } finally { retired.complete(Unit); receiver.stop(); scope.cancel(); surface.release(); texture.release() }
    }

    @Test fun t1039_formatChangeReplacesDisplayOnlyAfterOriginalNativeRetirement() = runBlocking {
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
        val requests = mutableListOf<MediaTask.Display>()
        val retired = CompletableDeferred<Unit>()
        val surface = Surface(SurfaceTexture(0))
        val receiver = RemoteDisplay(RuntimeEnvironment.getApplication(), scope) { task, _, _ ->
            requests.add(task)
            object : LifecycleRun {
                override suspend fun execute() = awaitCancellation()
                override fun cancel() {}
                override suspend fun retire() { retired.await() }
            }
        }
        try {
            receiver.token = "a".repeat(64); receiver.setSurface(view(surface)); receiver.start()
            val original = requests.single().format
            val changed = original.copy(fps = if (original.fps == 60) 30 else 60)
            receiver.setStreamFormat(changed)
            receiver.setStreamFormat(changed)
            assertEquals(1, requests.size)
            retired.complete(Unit)
            withTimeout(2000) { while (requests.size != 2) delay(1) }
            assertEquals(changed, requests.last().format)
            assertEquals(requests.first().routes, requests.last().routes)
            receiver.setStreamFormat(original)
            withTimeout(2000) { while (requests.size != 3) delay(1) }
            assertEquals(original, requests.last().format)
        } finally { retired.complete(Unit); receiver.stop(); scope.cancel(); surface.release() }
    }

    @Test fun t1180TerminalGenerationRejectsBeforeWorkerAdmission() = runBlocking {
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
        val surface = Surface(SurfaceTexture(0))
        var admitted = 0
        val receiver = RemoteDisplay(RuntimeEnvironment.getApplication(), scope,
            initialGeneration = Long.MAX_VALUE) { _, _, _ ->
            admitted++
            object : LifecycleRun {
                override suspend fun execute() = awaitCancellation()
                override fun cancel() {}
                override suspend fun retire() {}
            }
        }
        try {
            receiver.token = "a".repeat(64)
            receiver.setSurface(view(surface))
            receiver.start()
            assertEquals("T1180: terminal display admitted worker", 0, admitted)
            assertTrue(receiver.startupStatus.value!!.contains("generations exhausted"))
            repeat(3) { receiver.stop(); receiver.start() }
            assertEquals(0, admitted)
        } finally {
            receiver.stop(); scope.coroutineContext[Job]!!.cancelAndJoin(); surface.release()
        }
    }

    @Test fun t1180LastAdmissionRevokesReceiptsAndFundsStuckOriginalCleanup() = runBlocking {
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
        val surface = Surface(SurfaceTexture(0))
        val retired = CompletableDeferred<Unit>()
        val callbacks = mutableListOf<(WorkerEvent) -> Unit>()
        var settlements = 0
        val receiver = RemoteDisplay(RuntimeEnvironment.getApplication(), scope,
            initialGeneration = Long.MAX_VALUE - 1) { _, _, report ->
            callbacks.add(report)
            object : LifecycleRun {
                override suspend fun execute() = awaitCancellation()
                override fun cancel() {}
                override suspend fun retire() { retired.await(); settlements++ }
            }
        }
        try {
            receiver.token = "a".repeat(64); receiver.setSurface(view(surface)); receiver.start()
            var receipt: RenderAcknowledgement? = null
            receiver.onFrameRendered = { receipt = it }
            callbacks.single()(WorkerEvent.Rendered(1, 1, null))
            assertTrue(receipt!!.current())
            receiver.setStreamFormat(DecoderFormat("video/avc", 640, 480, 30))
            assertFalse(receipt!!.current())
            callbacks.single()(WorkerEvent.Display(true, 99f, 99f, "stale", null, DecoderDiagnostics()))
            callbacks.single()(WorkerEvent.Rendered(2, 2, null))
            assertEquals(1, receipt!!.sequence)
            assertEquals(0f, receiver.getFps())
            assertEquals(1, callbacks.size)
            assertEquals(0, settlements)
            retired.complete(Unit)
            yield()
            assertEquals("T1180: exhausted replacement admitted after original retirement", 1, callbacks.size)
            assertEquals(1, settlements)
            repeat(3) { receiver.stop(); receiver.start() }
            assertEquals(1, callbacks.size)
        } finally {
            retired.complete(Unit); receiver.stop()
            scope.coroutineContext[Job]!!.cancelAndJoin(); surface.release()
        }
    }

    @Test fun t1180TerminalFailedCompletionRevokesReceiptsAndCannotRestart() = runBlocking {
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
        val surface = Surface(SurfaceTexture(0))
        val completed = CompletableDeferred<Unit>()
        val callbacks = mutableListOf<(WorkerEvent) -> Unit>()
        var settlements = 0
        val receiver = RemoteDisplay(RuntimeEnvironment.getApplication(), scope,
            initialGeneration = Long.MAX_VALUE - 1) { _, _, report ->
            callbacks.add(report)
            object : LifecycleRun {
                override suspend fun execute() { completed.await(); error("terminal worker failed") }
                override fun cancel() {}
                override suspend fun retire() { settlements++ }
            }
        }
        try {
            receiver.token = "a".repeat(64); receiver.setSurface(view(surface)); receiver.start()
            var receipt: RenderAcknowledgement? = null
            receiver.onFrameRendered = { receipt = it }
            callbacks.single()(WorkerEvent.Rendered(1, 1, null))
            assertTrue(receipt!!.current())
            completed.complete(Unit)
            assertFalse(receipt!!.current())
            assertEquals("terminal worker failed", receiver.startupStatus.value)
            assertEquals(1, settlements)
            receiver.start()
            assertEquals("T1180: terminal failure revived worker", 1, callbacks.size)
            callbacks.single()(WorkerEvent.Display(true, 99f, 99f, "stale", null, DecoderDiagnostics()))
            assertEquals(0f, receiver.getFps())
        } finally {
            completed.complete(Unit); receiver.stop()
            scope.coroutineContext[Job]!!.cancelAndJoin(); surface.release()
        }
    }

    private class Queued : CoroutineDispatcher() {
        private val pending = ArrayDeque<Runnable>()
        override fun dispatch(context: kotlin.coroutines.CoroutineContext, block: Runnable) { pending.add(block) }
        fun drain() { while (pending.isNotEmpty()) pending.removeFirst().run() }
    }

    @Test fun t1180QueuedOriginalStatusCannotPublishAfterTerminalReplacement() = runBlocking {
        val dispatcher = Queued()
        val scope = CoroutineScope(SupervisorJob() + dispatcher)
        val surface = Surface(SurfaceTexture(0))
        val callbacks = mutableListOf<(WorkerEvent) -> Unit>()
        var settlements = 0
        val receiver = RemoteDisplay(RuntimeEnvironment.getApplication(), scope,
            initialGeneration = Long.MAX_VALUE - 1) { _, _, report ->
            callbacks.add(report)
            object : LifecycleRun {
                override suspend fun execute() = awaitCancellation()
                override fun cancel() {}
                override suspend fun retire() { settlements++ }
            }
        }
        try {
            receiver.token = "a".repeat(64); receiver.setSurface(view(surface)); receiver.start()
            dispatcher.drain()
            callbacks.single()(WorkerEvent.Display(true, 99f, 99f, "stale queued", null, DecoderDiagnostics()))
            receiver.setStreamFormat(DecoderFormat("video/avc", 64, 64, 30))
            dispatcher.drain()
            assertEquals(0f, receiver.getFps())
            assertNotEquals("stale queued", receiver.startupStatus.value)
            assertEquals(1, callbacks.size)
            assertEquals(1, settlements)
        } finally {
            receiver.stop(); scope.cancel(); dispatcher.drain()
            scope.coroutineContext[Job]!!.join(); surface.release()
        }
    }

    @Test fun t1180InvalidSeedRejectsBeforeWorkerFactory() {
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
        var admitted = 0
        try {
            for (seed in listOf(Long.MIN_VALUE, -1L)) {
                assertThrows(IllegalArgumentException::class.java) {
                    RemoteDisplay(RuntimeEnvironment.getApplication(), scope, initialGeneration = seed) { _, _, _ ->
                        admitted++; error("Worker must not be admitted")
                    }
                }
            }
            assertEquals(0, admitted)
        } finally { scope.cancel() }
    }

}
