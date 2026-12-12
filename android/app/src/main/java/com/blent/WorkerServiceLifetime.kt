package com.blent

import android.os.Binder
import android.os.IBinder
import android.os.Parcel
import kotlinx.coroutines.*
import java.util.concurrent.atomic.AtomicBoolean

internal enum class WorkerServiceMode(
    val strictGeneration: Boolean,
    val linkBeforeExecution: Boolean,
    val cancelOnce: Boolean,
    val retainFirstFailure: Boolean,
) {
    MEDIA(false, true, false, false),
    CONNECTION(true, false, true, true),
}

internal data class WorkerCompletion(val failure: Exception?, val released: Boolean)

/** Service-process owner of the first START, its callback and its retained run.
 * STOP requests cancellation. Ended follows retirement attempts, and only the
 * client observing original process death can settle forced retirement. */
internal class WorkerServiceLifetime<R : LifecycleRun>(
    private val mode: WorkerServiceMode,
    private val terminate: () -> Unit,
    private val ended: (WorkerCompletion) -> Unit,
    private val running: (R) -> Unit = {},
    private val settled: () -> Unit = {},
    dispatcher: CoroutineDispatcher = Dispatchers.IO,
) {
    private val scope = CoroutineScope(SupervisorJob() + dispatcher)
    private val admission = AtomicBoolean()
    private val stopping = AtomicBoolean()
    private val cancelSent = AtomicBoolean()
    @Volatile var generation = 0L
        private set
    @Volatile var finished = false
        private set
    private var execution: Job? = null
    // Keep an uncertain native borrow reachable until process death.
    private var borrowedRelease: (() -> Unit)? = null
    @Volatile private var run: R? = null
    @Volatile private var callback: IBinder? = null
    private val clientDeath = IBinder.DeathRecipient { terminate() }

    val admitted: Boolean get() = admission.get()
    val stopped: Boolean get() = stopping.get()

    fun admit(): Boolean = !stopped && admission.compareAndSet(false, true)

    @Synchronized fun bind(revision: Long, binder: IBinder): IBinder {
        require(revision > 0)
        check(!mode.strictGeneration || generation == 0L || generation == revision) { "Connection process already owned" }
        generation = revision
        return binder
    }

    fun binder(
        readGeneration: (Parcel, Int) -> Long,
        command: (Int, Long, Parcel) -> Boolean,
        rejected: (Int, Int, Exception) -> Unit = { _, _, _ -> },
    ): IBinder = object : Binder() {
        override fun onTransact(code: Int, data: Parcel, reply: Parcel?, flags: Int): Boolean = try {
            val revision = readGeneration(data, flags)
            synchronized(this@WorkerServiceLifetime) { command(code, revision, data) }
        } catch (error: Exception) {
            rejected(code, flags, error)
            terminate()
            false
        }
    }

    fun launch(task: suspend CoroutineScope.() -> Unit): Job = scope.launch(block = task)

    @OptIn(ExperimentalCoroutinesApi::class)
    fun start(remote: IBinder, deliver: suspend () -> Unit, create: () -> R, release: () -> Unit = {}) {
        borrowedRelease = release
        callback = remote
        if (mode.linkBeforeExecution) linkAndDeliver(remote, deliver)
        // Admission already owns the borrowed surface, even before the dispatcher runs.
        execution = scope.launch(start = CoroutineStart.ATOMIC) { execute(remote, deliver, create) }
    }

    private fun linkAndDeliver(remote: IBinder, deliver: suspend () -> Unit) {
        remote.linkToDeath(clientDeath, 0)
        launch {
            try { deliver() }
            catch (error: Exception) {
                if (mode.linkBeforeExecution || error !is CancellationException) terminate()
            }
        }
    }

    private fun linkOnExecution(remote: IBinder, deliver: suspend () -> Unit) {
        if (mode.linkBeforeExecution) return
        try { linkAndDeliver(remote, deliver) }
        catch (error: Exception) { terminate(); throw error }
    }

    private suspend fun execute(remote: IBinder, deliver: suspend () -> Unit, create: () -> R) {
        var failure: Exception? = null
        try {
            linkOnExecution(remote, deliver)
            currentCoroutineContext().ensureActive()
            if (stopped) return
            val owned = create()
            run = owned
            if (stopped) return
            running(owned)
            owned.execute()
        } catch (error: Exception) {
            if (error !is CancellationException) failure = error
        } finally {
            withContext(NonCancellable) {
                try { finish(failure) }
                finally { finished = true; settled() }
            }
        }
    }

    private suspend fun finish(original: Exception?) {
        var failure = original
        try { run?.let(::cancelNative) } catch (error: Exception) { failure = reportFailure(failure, error) }
        // The native run may still borrow the surface if its retirement throws.
        val completion = try {
            run?.retire()
            borrowedRelease?.invoke()
            borrowedRelease = null
            WorkerCompletion(failure, released = true)
        } catch (error: Exception) {
            WorkerCompletion(reportFailure(failure, error), released = false)
        }
        finished = true
        ended(completion)
    }

    private fun reportFailure(original: Exception?, cleanup: Exception): Exception =
        if (mode.retainFirstFailure) original ?: cleanup else cleanup

    private fun cancelNative(owned: R) {
        if (!mode.cancelOnce || cancelSent.compareAndSet(false, true)) owned.cancel()
    }

    fun stop() {
        if (!stopping.compareAndSet(false, true)) return
        execution?.cancel()
        launch {
            try { run?.let(::cancelNative) }
            catch (_: Exception) { terminate() }
        }
    }

    fun destroy(close: () -> Unit) {
        try { callback?.unlinkToDeath(clientDeath, 0) }
        finally {
            scope.cancel()
            close()
            terminate()
        }
    }
}
