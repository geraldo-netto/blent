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

/** Service-process owner of the first START, its callback and its retained run.
 * STOP requests cancellation. Ended follows retirement attempts, and only the
 * client observing original process death can settle forced retirement. */
internal class WorkerServiceLifetime<R : LifecycleRun>(
    private val mode: WorkerServiceMode,
    private val terminate: () -> Unit,
    private val ended: (Exception?) -> Unit,
    private val running: (R) -> Unit = {},
    private val settled: () -> Unit = {},
) {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val admission = AtomicBoolean()
    private val stopping = AtomicBoolean()
    private val cancelSent = AtomicBoolean()
    @Volatile var generation = 0L
        private set
    @Volatile var finished = false
        private set
    private var execution: Job? = null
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

    fun start(remote: IBinder, deliver: suspend () -> Unit, create: () -> R, release: () -> Unit = {}) {
        callback = remote
        if (mode.linkBeforeExecution) linkAndDeliver(remote, deliver)
        execution = launch { execute(remote, deliver, create, release) }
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

    private suspend fun execute(remote: IBinder, deliver: suspend () -> Unit, create: () -> R, release: () -> Unit) {
        var failure: Exception? = null
        try {
            linkOnExecution(remote, deliver)
            val owned = create()
            run = owned
            if (stopped) return
            running(owned)
            owned.execute()
        } catch (error: Exception) {
            if (error !is CancellationException) failure = error
        } finally {
            withContext(NonCancellable) {
                try { finish(failure, release) }
                finally { finished = true; settled() }
            }
        }
    }

    private suspend fun finish(original: Exception?, release: () -> Unit) {
        var failure = original
        try { run?.let(::cancelNative) } catch (error: Exception) { failure = reportFailure(failure, error) }
        try { run?.retire() } catch (error: Exception) { failure = reportFailure(failure, error) }
        try { release() } catch (error: Exception) { failure = reportFailure(failure, error) }
        finished = true
        ended(failure)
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
