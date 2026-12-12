package com.blent

import android.content.*
import android.os.*
import kotlinx.coroutines.*
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import java.util.concurrent.CopyOnWriteArrayList

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [27, 34])
class AndroidWorkerRunTest {
    private class PausedUi : CoroutineDispatcher() {
        private val pending = java.util.concurrent.ConcurrentLinkedQueue<Runnable>()
        var executed = 0
            private set
        override fun dispatch(context: kotlin.coroutines.CoroutineContext, block: Runnable) { pending.add(block) }
        fun drain() {
            while (true) {
                val next = pending.poll() ?: return
                executed++
                next.run()
            }
        }
    }

    @Test fun t1562PausedUiStillDeliversLatestReceiptWithoutAnotherUiCallback() = runBlocking {
        val ui = PausedUi()
        val scope = CoroutineScope(SupervisorJob() + ui)
        val latest = java.util.concurrent.atomic.AtomicInteger(-1)
        val callerReports = java.util.concurrent.atomic.AtomicInteger()
        val caller = Thread.currentThread().id
        val endpoint = Endpoint().apply { start = { it.emit(WorkerEvent.Rendered(0, 1, null)) } }
        val run = AndroidWorkerRun(Context(endpoint), task, report = {
            if (Thread.currentThread().id == caller) callerReports.incrementAndGet()
            latest.set((it as WorkerEvent.Rendered).sequence)
        }, graceMillis = 1)
        val active = scope.async { runCatching { run.execute() } }
        try {
            withTimeout(3000) { while (latest.get() < 0) { ui.drain(); delay(1) } }
            val before = ui.executed
            repeat(1000) { endpoint.emit(WorkerEvent.Rendered(it + 1, 1, null)) }
            withTimeout(3000) { while (latest.get() != 1000) delay(1) }
            assertEquals(before, ui.executed)
            assertEquals(0, callerReports.get())
            assertTrue(active.isActive)
            println("T1562 receipts=1000 latest=1000 additional_ui_callbacks=${ui.executed - before} ui_report_callbacks=${callerReports.get()}")
        } finally {
            run.cancel()
            withTimeout(3000) { while (!active.isCompleted) { ui.drain(); delay(1) } }
            run.retire(); scope.cancel(); ui.drain()
        }
    }

    @Test fun t1562RenderedCallbacksDoNotRunOnTheCallingUiDispatcher() = runBlocking {
        val caller = Thread.currentThread().id
        val reported = CompletableDeferred<Long>()
        val endpoint = Endpoint().apply { start = { it.emit(WorkerEvent.Rendered(1, 1, null)) } }
        val run = AndroidWorkerRun(Context(endpoint), task,
            report = { reported.complete(Thread.currentThread().id) }, graceMillis = 1)
        val active = async { runCatching { run.execute() } }
        try {
            val thread = withTimeout(3000) { reported.await() }
            assertNotEquals("T1562 render acknowledgement used the caller/UI dispatcher", caller, thread)
        } finally {
            run.cancel(); active.await(); run.retire()
        }
    }

    private val task = MediaTask.Metadata(640, 480, 30)
    private class Endpoint : Binder() {
        val deaths = CopyOnWriteArrayList<IBinder.DeathRecipient>()
        val commands = CopyOnWriteArrayList<Int>()
        var revision = 0L
        var callback: IBinder? = null
        var killWorks = true
        @Volatile var alive = true
        val startEntered = java.util.concurrent.CountDownLatch(1)
        var startGate: java.util.concurrent.CountDownLatch? = null
        val stopEntered = java.util.concurrent.CountDownLatch(1)
        var stopGate: java.util.concurrent.CountDownLatch? = null
        val exitEntered = java.util.concurrent.CountDownLatch(1)
        var exitGate: java.util.concurrent.CountDownLatch? = null
        override fun isBinderAlive() = alive
        var link: (Endpoint) -> Unit = {}
        var failLink = false
        var failStop = false
        var stop: (Endpoint) -> Unit = {}
        var start: (Endpoint) -> Unit = { it.emit(WorkerEvent.Result("ok")); it.emit(WorkerEvent.Ended(null, released = true)) }
        override fun linkToDeath(recipient: IBinder.DeathRecipient, flags: Int) {
            if (failLink) throw RemoteException("dead binding")
            deaths.add(recipient)
            link(this)
        }
        val unlinks = java.util.concurrent.atomic.AtomicInteger()
        override fun unlinkToDeath(recipient: IBinder.DeathRecipient, flags: Int): Boolean {
            unlinks.incrementAndGet()
            return deaths.remove(recipient)
        }
        override fun onTransact(code: Int, data: Parcel, reply: Parcel?, flags: Int): Boolean {
            WorkerIpc.validate(data, WorkerIpc.REQUEST)
            revision = data.readLong(); commands.add(code)
            when (code) {
                WorkerIpc.START -> {
                    startGate?.let { startEntered.countDown(); check(it.await(3, java.util.concurrent.TimeUnit.SECONDS)) }
                    MediaTaskJson.decode(requireNotNull(data.readString())); callback = data.readStrongBinder(); start(this) }
                WorkerIpc.STOP -> {
                    stopGate?.let { stopEntered.countDown(); check(it.await(3, java.util.concurrent.TimeUnit.SECONDS)) }
                    if (failStop) throw RemoteException("stop failed")
                    stop(this)
                }
                WorkerIpc.EXIT -> {
                    if (killWorks) { alive = false; deaths.toList().forEach { it.binderDied() } }
                    exitGate?.let { exitEntered.countDown(); check(it.await(3, java.util.concurrent.TimeUnit.SECONDS)) }
                }
            }
            return true
        }
        fun emit(event: WorkerEvent, generation: Long = revision) = raw(WorkerEventJson.encode(event), generation)
        fun raw(text: String, generation: Long = revision) = WorkerIpc.event(checkNotNull(callback), generation, text)
    }
    private class Context(val endpoint: Endpoint) : ContextWrapper(RuntimeEnvironment.getApplication()) {
        var flags = 0
        var applicationReads = 0
        val bindingReady = CompletableDeferred<Unit>()
        var binds = 0
        var unbinds = 0
        var accept = true
        var error = false
        var nullBinding = false
        var connect = true
        var unbindError = false
        lateinit var connection: ServiceConnection
        lateinit var component: ComponentName
        override fun getApplicationContext(): android.content.Context { applicationReads++; return this }
        override fun bindService(intent: Intent, connection: ServiceConnection, flags: Int): Boolean {
            binds++; this.flags = flags; this.connection = connection; component = intent.component!!
            bindingReady.complete(Unit)
            if (error) throw SecurityException("bind denied")
            if (!accept) return false
            if (nullBinding) connection.onNullBinding(component)
            else if (connect) connection.onServiceConnected(component, endpoint)
            return true
        }
        override fun unbindService(connection: ServiceConnection) {
            unbinds++
            if (unbindError) throw IllegalArgumentException("unbind failed")
        }
    }
    @Test fun t809_workerResultRequiresGenerationAndConfirmedDeathBeforeRetirement() = runBlocking {
        val endpoint = Endpoint().apply { start = {
            it.emit(WorkerEvent.Status("stale"), it.revision - 1)
            it.emit(WorkerEvent.Result("ok")); it.emit(WorkerEvent.Ended(null, released = true))
        } }
        val context = Context(endpoint)
        val events = mutableListOf<WorkerEvent>()
        val run = AndroidWorkerRun(context, task, report = events::add, graceMillis = 1, exitMillis = 1000)
        run.execute(); run.retire()
        assertEquals(listOf(WorkerEvent.Result("ok")), events)
        assertTrue(endpoint.commands.containsAll(listOf(WorkerIpc.START, WorkerIpc.STOP, WorkerIpc.EXIT)))
        assertEquals(1, context.unbinds); assertTrue(endpoint.deaths.isEmpty())
        assertTrue(context.flags and android.content.Context.BIND_AUTO_CREATE != 0)
        if (Build.VERSION.SDK_INT >= 30) assertTrue(context.flags and android.content.Context.BIND_INCLUDE_CAPABILITIES != 0)
        run.retire(); assertEquals(1, context.unbinds)
    }
    @Test fun t809_stopAndDeathAreResponsiveWithoutNativeCompletion() = runBlocking {
        val endpoint = Endpoint().apply { start = {} }
        val context = Context(endpoint)
        val run = AndroidWorkerRun(context, task, graceMillis = 5, exitMillis = 1000)
        val active = async(Dispatchers.Default) { runCatching { run.execute() } }
        withTimeout(1000) { while (endpoint.callback == null) delay(1) }
        run.cancel(); run.retire()
        assertTrue(withTimeout(1000) { active.await() }.isFailure)
        val dead = Endpoint().apply { start = { deaths.toList().forEach { it.binderDied() } } }
        val killed = AndroidWorkerRun(Context(dead), task, graceMillis = 1, exitMillis = 1000)
        assertTrue(runCatching { killed.execute() }.isFailure)
        killed.retire()
    }
    @Test fun t809_failedExitRemainsUnconfirmedAndTransportFailuresRetire() = runBlocking {
        val endpoint = Endpoint().apply { killWorks = false; failStop = true }
        val context = Context(endpoint)
        val run = AndroidWorkerRun(context, task, graceMillis = 1, exitMillis = 30)
        run.execute()
        assertTrue(runCatching { run.retire() }.exceptionOrNull() is TimeoutCancellationException)
        assertEquals("T885 keep incomplete ownership bound", 0, context.unbinds)
        endpoint.alive = false; run.retire(); assertEquals(1, context.unbinds)
        val error = Endpoint().apply { start = { it.emit(WorkerEvent.Ended("native failed", released = true)) } }
        val failed = AndroidWorkerRun(Context(error), task, graceMillis = 1)
        assertEquals("native failed", runCatching { failed.execute() }.exceptionOrNull()?.message)
        failed.retire()
    }
    @Test fun t2446LateDeathRetiresOriginalBeforeAdmittingReplacement() = runBlocking {
        val endpoint = Endpoint().apply { killWorks = false }
        val context = Context(endpoint)
        val original = AndroidWorkerRun(context, task, graceMillis = 1, exitMillis = 30)
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        val lane = ResourceLane(scope, {}, deadlineMillis = 60)
        val retired = CompletableDeferred<ResourceRetirement>()
        val replacement = CompletableDeferred<Unit>()
        try {
            lane.replace({ MediaConsumerRun(null, { true }) { original } }, {}, retired::complete)
            awaitLateExit(endpoint)
            withTimeout(3000) { while (!lane.stalled && lane.error == null) delay(1) }
            assertNull("T2446 the wait bound cannot quarantine a pending Binder death", lane.error)
            assertTrue(lane.stalled)
            lane.replace({
                replacement.complete(Unit)
                AndroidWorkerRun(Context(Endpoint()), task)
            }, {})
            assertFalse(replacement.isCompleted)
            assertFalse(retired.isCompleted)
            assertEquals(0, context.unbinds)
            assertEquals(0, endpoint.unlinks.get())
            endpoint.deaths.single().binderDied()
            assertEquals(ResourceRetirement.RETIRED, withTimeout(3000) { retired.await() })
            withTimeout(3000) { replacement.await() }
            assertCleanedOnce(endpoint, context)
        } finally {
            endpoint.alive = false
            scope.coroutineContext[Job]!!.cancelAndJoin()
            original.retire()
        }
    }

    @Test fun t2446LateMetadataDeathReturnsQueryCapacity() = runBlocking {
        val endpoint = Endpoint().apply { killWorks = false }
        val context = Context(endpoint)
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        lateinit var original: AndroidWorkerRun
        val queries = WorkerQueries({ request, report ->
            AndroidWorkerRun(context, request, report = report, graceMillis = 1, exitMillis = 30)
                .also { original = it }
        }, scope = scope)
        try {
            assertEquals("ok", queries.query(task))
            awaitLateExit(endpoint)
            assertTrue(queries.busy)
            assertEquals(0, context.unbinds)
            endpoint.alive = false
            withTimeout(3000) { while (queries.busy) delay(1) }
            assertCleanedOnce(endpoint, context)
        } finally {
            endpoint.alive = false
            scope.coroutineContext[Job]!!.cancelAndJoin()
            original.retire()
        }
    }

    @Test fun t2446LateLinkReturnAfterDeathKeepsOriginalBindingUntilSettled() = runBlocking {
        val release = java.util.concurrent.CountDownLatch(1)
        val linked = CompletableDeferred<Unit>()
        val endpoint = Endpoint().apply {
            link = {
                it.alive = false
                it.deaths.single().binderDied()
                linked.complete(Unit)
                release.await()
            }
        }
        val context = Context(endpoint).apply { connect = false }
        val original = AndroidWorkerRun(context, task, graceMillis = 1, exitMillis = 30)
        val retired = CompletableDeferred<ResourceRetirement>()
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        val lane = ResourceLane(scope, {}, deadlineMillis = 60)
        lane.replace({ original }, {}, retired::complete)
        val callback = launch(Dispatchers.IO) {
            context.bindingReady.await()
            context.connection.onServiceConnected(context.component, endpoint)
        }
        try {
            withTimeout(3000) { linked.await() }
            delay(150)
            assertFalse(retired.isCompleted)
            assertEquals(0, context.unbinds)
            assertEquals(0, endpoint.unlinks.get())
            release.countDown()
            assertEquals(ResourceRetirement.RETIRED, withTimeout(3000) { retired.await() })
            assertEquals(1, context.unbinds)
            assertEquals(1, endpoint.unlinks.get())
            assertFalse(WorkerIpc.START in endpoint.commands)
        } finally {
            release.countDown()
            callback.cancelAndJoin()
            scope.coroutineContext[Job]!!.cancelAndJoin()
            original.retire()
        }
    }

    @Test fun t2446ManagedNativeFailureStillQuarantinesOwner() = runBlocking {
        val endpoint = Endpoint()
        val context = Context(endpoint).apply { unbindError = true }
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        val lane = ResourceLane(scope, {})
        try {
            lane.replace({ AndroidWorkerRun(context, task, graceMillis = 1) }, {})
            withTimeout(3000) { while (lane.error == null) delay(1) }
            assertEquals("unbind failed", lane.error?.message)
            assertThrows(IllegalStateException::class.java) { lane.checkAvailable() }
            assertEquals(1, context.unbinds)
            assertEquals(0, endpoint.unlinks.get())
        } finally {
            scope.coroutineContext[Job]!!.cancelAndJoin()
        }
    }

    private suspend fun awaitLateExit(endpoint: Endpoint) {
        withTimeout(3000) { while (WorkerIpc.EXIT !in endpoint.commands) delay(1) }
        delay(150) // Hold the original alive across five 30 ms retirement waits.
    }

    private fun assertCleanedOnce(endpoint: Endpoint, context: Context) {
        assertEquals(1, context.unbinds)
        assertEquals(1, endpoint.unlinks.get())
        assertTrue(endpoint.deaths.isEmpty())
        assertEquals(1, endpoint.commands.count { it == WorkerIpc.STOP })
        assertEquals(1, endpoint.commands.count { it == WorkerIpc.EXIT })
    }

    @Test fun t809_bindFailureCancellationAndLateConnectionsNeverStartNativeWork() = runBlocking {
        for (mode in 0..4) {
            val endpoint = Endpoint()
            val context = Context(endpoint).apply {
                accept = mode != 0; error = mode == 1; nullBinding = mode == 2
                endpoint.failLink = mode == 3; connect = mode != 4
            }
            val run = AndroidWorkerRun(context, task, graceMillis = 1, exitMillis = 100)
            if (mode == 4) {
                val pending = async(Dispatchers.Default) { runCatching { run.execute() } }
                withTimeout(1000) { while (context.binds == 0) delay(1) }
                run.cancel(); pending.cancelAndJoin(); run.retire()
                context.connection.onServiceConnected(context.component, endpoint)
            } else {
                assertTrue(runCatching { run.execute() }.isFailure)
                run.retire()
            }
            assertFalse(endpoint.commands.contains(WorkerIpc.START))
        }
        val context = Context(Endpoint())
        val cancelled = AndroidWorkerRun(context, task)
        cancelled.cancel()
        assertTrue(runCatching { cancelled.execute() }.isFailure)
        cancelled.retire(); assertEquals(0, context.binds)
    }
    @Test fun t809_invalidAndOverloadedEventsCannotGrowTheQueue() = runBlocking {
        for (bad in listOf("{\"x\":" + "[".repeat(100) + "0" + "]".repeat(100) + "}", " ".repeat(262145))) {
            val endpoint = Endpoint().apply { start = { it.raw(bad) } }
            val run = AndroidWorkerRun(Context(endpoint), task, graceMillis = 1)
            assertTrue(runCatching { withTimeout(1000) { run.execute() } }.isFailure)
            run.retire()
        }
        val endpoint = Endpoint().apply { start = { remote -> repeat(40) { remote.emit(WorkerEvent.Status("queued")) } } }
        val run = AndroidWorkerRun(Context(endpoint), task, graceMillis = 1)
        assertTrue(runCatching { withTimeout(1000) { run.execute() } }.isFailure)
        run.retire()
    }
    @Test fun t809_frameworkDisconnectAndBindingDeathEndTheRun() = runBlocking {
        for (bindingDeath in listOf(false, true)) {
            val endpoint = Endpoint().apply { start = {} }
            val context = Context(endpoint)
            val run = AndroidWorkerRun(context, task, graceMillis = 1)
            val active = async(Dispatchers.Default) { runCatching { run.execute() } }
            withTimeout(1000) { while (endpoint.callback == null) delay(1) }
            if (bindingDeath) context.connection.onBindingDied(context.component)
            else context.connection.onServiceDisconnected(context.component)
            assertTrue(withTimeout(1000) { active.await() }.isFailure)
            run.retire(); assertEquals(1, context.unbinds)
        }
    }
    @Test fun t809_serviceClassMappingAndParcelBoundsAreExplicit() {
        val app = RuntimeEnvironment.getApplication()
        val token = "a".repeat(64)
        val tasks = listOf(task, MediaTask.Display(AdbDisplayRoutes.create(token), DecoderFormat("video/avc", 1, 1, 30)),
            MediaTask.Camera(CameraEndpoint(token, 1, 640, 480, 30, 1000), CameraLens.REAR, 0),
            MediaTask.Audio(AudioEndpoint(token, 1, 1, 1, 40, false), AudioPreferences()),
            MediaTask.Audio(AudioEndpoint(token, 1, 2, 1, 40, false), AudioPreferences()))
        assertEquals(5, tasks.map { AndroidWorkerRun(app, it).serviceClass(it) }.toSet().size)
        val parcel = Parcel.obtain()
        try { assertThrows(IllegalArgumentException::class.java) { WorkerIpc.validate(parcel, "missing") } }
        finally { parcel.recycle() }
        assertThrows(IllegalArgumentException::class.java) { WorkerIpc.command(Endpoint(), WorkerIpc.START, 1, "x".repeat(400000)) }
        assertThrows(IllegalArgumentException::class.java) { WorkerIpc.event(Endpoint(), 1, "x".repeat(400000)) }
    }
    @Test fun t885BindingLossCannotProveDeathOrReleaseOriginalNativeOwner() = runBlocking {
        for (bindingDeath in listOf(false, true)) {
            val endpoint = Endpoint().apply { start = {}; killWorks = false }
            val context = Context(endpoint)
            val run = AndroidWorkerRun(context, task, graceMillis = 1, exitMillis = 30)
            val execution = async(Dispatchers.Default) { runCatching { run.execute() } }
            try {
                withTimeout(1000) { while (endpoint.callback == null) delay(1) }
                if (bindingDeath) context.connection.onBindingDied(context.component)
                else context.connection.onServiceDisconnected(context.component)
                assertTrue(withTimeout(1000) { execution.await() }.isFailure)
                assertTrue("T885 live Binder must not grant retirement",
                    runCatching { run.retire() }.exceptionOrNull() is TimeoutCancellationException)
                assertEquals("T885 incomplete native owner must remain bound", 0, context.unbinds)
                endpoint.deaths.toList().forEach { it.binderDied() }
                run.retire(); assertEquals(1, context.unbinds)
            } finally {
                endpoint.deaths.toList().forEach { it.binderDied() }
                run.cancel(); withTimeout(1000) { execution.await() }; run.retire()
            }
        }
    }

    @Test fun t885BlockedNativeControlCallsRemainOwnedAfterConfirmedDeath() = runBlocking {
        for (stop in listOf(false, true)) {
            val release = java.util.concurrent.CountDownLatch(1)
            val endpoint = Endpoint().apply { if (stop) stopGate = release else exitGate = release }
            val context = Context(endpoint)
            val run = AndroidWorkerRun(context, task, graceMillis = 1, exitMillis = 30)
            try {
                run.execute(); run.cancel()
                val entered = if (stop) endpoint.stopEntered else endpoint.exitEntered
                withContext(Dispatchers.IO) { check(entered.await(2, java.util.concurrent.TimeUnit.SECONDS)) }
                withTimeout(1000) { while (endpoint.alive) delay(1) }
                assertTrue("T885 process exit cannot release a still-running native IPC call", runCatching { run.retire() }.isFailure)
                assertEquals(0, context.unbinds)
            } finally { release.countDown(); run.retire() }
            assertEquals(1, context.unbinds)
        }
    }
    @Test fun t1725AsynchronousDeathLinkMustSettleBeforeRetirement() = runBlocking {
        val release = java.util.concurrent.CountDownLatch(1)
        val linked = CompletableDeferred<Unit>()
        val endpoint = Endpoint().apply {
            link = { original ->
                original.alive = false
                original.deaths.toList().forEach { it.binderDied() }
                linked.complete(Unit)
                release.await()
            }
        }
        val context = Context(endpoint).apply { connect = false }
        val run = AndroidWorkerRun(context, task, graceMillis = 1, exitMillis = 30)
        val execution = async(Dispatchers.Default) { runCatching { run.execute() } }
        val callback = async(Dispatchers.IO, start = CoroutineStart.LAZY) {
            context.connection.onServiceConnected(context.component, endpoint)
        }
        try {
            withTimeout(1000) { context.bindingReady.await() }
            callback.start()
            withTimeout(1000) { linked.await(); execution.await() }
            assertTrue("T1725 original death-link still running after observed process death",
                runCatching { run.retire() }.exceptionOrNull() is TimeoutCancellationException)
            assertEquals("T1725 original binding retained until link call settles", 0, context.unbinds)
            assertTrue(endpoint.deaths.isNotEmpty())
            assertFalse(callback.isCompleted)
        } finally {
            release.countDown()
            callback.cancel(); callback.join()
            run.cancel(); execution.join(); run.retire()
        }
        assertEquals(1, context.unbinds)
        assertTrue(endpoint.deaths.isEmpty())
        assertFalse(endpoint.commands.contains(WorkerIpc.START))
    }

    @Test fun t885StartCallCannotOutliveSuccessfulRetirement() = runBlocking {
        val release = java.util.concurrent.CountDownLatch(1)
        val endpoint = Endpoint().apply { startGate = release }
        val context = Context(endpoint)
        val run = AndroidWorkerRun(context, task, graceMillis = 1, exitMillis = 30)
        val execution = async(Dispatchers.Default) { runCatching { run.execute() } }
        try {
            withContext(Dispatchers.IO) { check(endpoint.startEntered.await(2, java.util.concurrent.TimeUnit.SECONDS)) }
            run.cancel()
            withTimeout(1000) { while (endpoint.alive) delay(1) }
            assertTrue("T885 blocked START remains owned after worker death", runCatching { run.retire() }.isFailure)
            assertEquals(0, context.unbinds)
        } finally {
            release.countDown(); withTimeout(1000) { execution.await() }; run.retire()
        }
        assertEquals(1, context.unbinds)
    }
    @Test fun t885FailedNativeUnbindCannotBeReportedAsRetirementOnRetry() = runBlocking {
        val context = Context(Endpoint()).apply { unbindError = true }
        val run = AndroidWorkerRun(context, task, graceMillis = 1)
        run.execute()
        repeat(2) {
            assertEquals("unbind failed", runCatching { run.retire() }.exceptionOrNull()?.message)
        }
        assertEquals("T885 uncertain native cleanup is never replayed", 1, context.unbinds)
    }

    @Test fun t885InvalidCleanupLimitsRejectBeforeBinding() {
        val context = Context(Endpoint())
        for (value in listOf(Long.MIN_VALUE, -1, 60001, Long.MAX_VALUE)) {
            assertThrows(IllegalArgumentException::class.java) { AndroidWorkerRun(context, task, graceMillis = value) }
        }
        for (value in listOf(Long.MIN_VALUE, -1, 0, 60001, Long.MAX_VALUE)) {
            assertThrows(IllegalArgumentException::class.java) { AndroidWorkerRun(context, task, exitMillis = value) }
        }
        for (value in listOf(1L, 60000L)) AndroidWorkerRun(context, task, graceMillis = value, exitMillis = value)
        AndroidWorkerRun(context, task, graceMillis = 0)
        assertEquals(0, context.binds)
    }

    @Test fun t1178ExhaustedConstructorRejectsBeforeContextBindingOrScopes() = runBlocking {
        val context = Context(Endpoint())
        val generations = WorkerGenerations(Long.MAX_VALUE)
        var unexpected: AndroidWorkerRun? = null
        try {
            assertThrows(IllegalStateException::class.java) {
                unexpected = AndroidWorkerRun(context, task, generations = generations)
            }
            assertEquals(0, context.applicationReads)
            assertEquals(0, context.binds)
            assertEquals(0, context.unbinds)
            assertTrue(context.endpoint.commands.isEmpty())
        } finally { unexpected?.retire() }
    }

    @Test fun t1178LastGenerationFiltersOldAndLateBinderEventsAndJoinsOriginal() = runBlocking {
        val events = CopyOnWriteArrayList<WorkerEvent>()
        val endpoint = Endpoint().apply { start = { remote ->
            for (revision in listOf(Long.MIN_VALUE, -1, 0, 1, Long.MAX_VALUE - 1)) {
                remote.emit(WorkerEvent.Status("stale"), revision)
            }
            remote.emit(WorkerEvent.Result("current"))
            remote.emit(WorkerEvent.Ended(null, released = true))
        } }
        val context = Context(endpoint)
        val generations = WorkerGenerations(Long.MAX_VALUE - 1)
        val run = AndroidWorkerRun(context, task, report = events::add,
            graceMillis = 1, exitMillis = 1000, generations = generations)
        try {
            run.execute()
            assertEquals(Long.MAX_VALUE, endpoint.revision)
            assertEquals(listOf(WorkerEvent.Result("current")), events)
            assertThrows(IllegalStateException::class.java) {
                AndroidWorkerRun(context, task, generations = generations)
            }
            run.cancel()
            endpoint.emit(WorkerEvent.Status("late"))
            assertEquals(listOf(WorkerEvent.Result("current")), events)
        } finally { run.retire() }
        assertEquals(1, context.binds)
        assertEquals(1, context.unbinds)
        assertTrue(endpoint.deaths.isEmpty())
        assertFalse(endpoint.alive)
        assertTrue(endpoint.commands.containsAll(listOf(WorkerIpc.START, WorkerIpc.STOP, WorkerIpc.EXIT)))
    }

    @Test fun t2445UnconfirmedReleaseRequiresFreshSurfaceEvenAfterOriginalDeath() = runBlocking {
        for (detail in listOf("", ",\"failure\":\"cleanup failed\"")) {
            val endpoint = Endpoint().apply {
                start = { it.raw("""{"type":"ended","released":false$detail}""") }
            }
            var invalidated = false
            val run = AndroidWorkerRun(Context(endpoint), task, onUncleanExit = { invalidated = true })
            try {
                runCatching { run.execute() }
            } finally { run.retire() }
            assertFalse(endpoint.alive)
            assertTrue("T2445 terminal event with unconfirmed release reused the original surface", invalidated)
        }
    }

    @Test fun t1563EndedAcknowledgementBypassesGraceButNotOriginalDeath() = runBlocking {
        for (endedBeforeStop in listOf(false, true)) {
            val endpoint = Endpoint().apply {
                killWorks = false
                start = { if (endedBeforeStop) it.emit(WorkerEvent.Ended(null, released = true)) }
                stop = { if (!endedBeforeStop) it.emit(WorkerEvent.Ended(null, released = true)) }
            }
            val context = Context(endpoint)
            val run = AndroidWorkerRun(context, task, graceMillis = 60000, exitMillis = 40)
            val execution = async(Dispatchers.Default) { runCatching { run.execute() } }
            try {
                withTimeout(2000) { while (endpoint.callback == null) delay(1) }
                run.cancel()
                val exited = withTimeoutOrNull(1000) {
                    while (!endpoint.commands.contains(WorkerIpc.EXIT)) delay(1)
                    true
                }
                assertEquals("T1563 Ended must trigger EXIT without consuming the grace period", true, exited)
                assertTrue(runCatching { run.retire() }.exceptionOrNull() is TimeoutCancellationException)
                assertEquals("T1563 Ended is not original process death", 0, context.unbinds)
            } finally {
                endpoint.alive = false
                endpoint.deaths.toList().forEach { it.binderDied() }
                execution.await(); run.retire()
            }
            assertEquals(1, context.unbinds)
        }
    }

    @Test fun t1563StaleAndNonterminalEventsCannotShortenGrace() = runBlocking {
        val endpoint = Endpoint().apply { start = {}; killWorks = false }
        val context = Context(endpoint)
        val run = AndroidWorkerRun(context, task, graceMillis = 60000, exitMillis = 1000)
        val execution = async(Dispatchers.Default) { runCatching { run.execute() } }
        try {
            withTimeout(2000) { while (endpoint.callback == null) delay(1) }
            run.cancel()
            withTimeout(2000) { while (!endpoint.commands.contains(WorkerIpc.STOP)) delay(1) }
            endpoint.emit(WorkerEvent.Ended(null, released = true), endpoint.revision - 1)
            endpoint.emit(WorkerEvent.Status("late"))
            delay(50)
            assertFalse(endpoint.commands.contains(WorkerIpc.EXIT))
            endpoint.emit(WorkerEvent.Ended("cleanup failed", released = false))
            withTimeout(1000) { while (!endpoint.commands.contains(WorkerIpc.EXIT)) delay(1) }
            assertEquals(0, context.unbinds)
        } finally {
            endpoint.alive = false
            endpoint.deaths.toList().forEach { it.binderDied() }
            execution.await(); run.retire()
        }
    }

    @Test fun t1563MeasureHostedRetirementWithDefaultGrace() = runBlocking {
        val endpoint = Endpoint().apply { start = {}; stop = { it.emit(WorkerEvent.Ended(null, released = true)) } }
        val context = Context(endpoint)
        val run = AndroidWorkerRun(context, task)
        val execution = async(Dispatchers.Default) { runCatching { run.execute() } }
        try {
            withTimeout(2000) { while (endpoint.callback == null) delay(1) }
            val started = System.nanoTime()
            run.cancel(); execution.await(); run.retire()
            val millis = (System.nanoTime() - started) / 1000000.0
            println("T1563 hosted_stop_to_retired_ms=$millis sdk=${Build.VERSION.SDK_INT}")
            assertEquals(1, context.unbinds)
            assertFalse(endpoint.alive)
            assertTrue(endpoint.commands.containsAll(listOf(WorkerIpc.START, WorkerIpc.STOP, WorkerIpc.EXIT)))
        } finally { run.cancel(); execution.await(); run.retire() }
    }

}
