package com.blent.connection

internal fun nativeWorkerThread(name: String, work: Runnable): Thread =
    Thread(work, name).apply { isDaemon = true }

/** Retains both threads through startup, stop and native settlement. Shares the
 * owner's monitor so stop and the owner's invalidation form one transition.
 * Native work and close run outside that monitor. The backend remains the owner
 * of late-created handles and must include them in its retirement result. */
internal class NativeWorkerPair(
    private val gate: Object,
    private val retirementTimeoutMs: Long,
    private val threads: (String, Runnable) -> Thread,
    private val signal: () -> Unit,
) {
    private var worker: Thread? = null
    private var closer: Thread? = null
    private var startFinished = false
    private var closeFinished = false
    // Owner reads and changes this state under gate.
    var stopped = false
        private set
    var closeError: Exception? = null
        private set
    private var stopDeadline = Long.MAX_VALUE

    fun start(
        closerName: String,
        workerName: String,
        close: () -> Unit,
        run: () -> Unit,
        startFailed: (Exception) -> Unit,
        closeFailed: (Exception) -> Unit = {},
    ) {
        try {
            closer = threads(closerName, Runnable { closeWhenStopped(close, closeFailed) })
            checkNotNull(closer).start()
            worker = threads(workerName, Runnable(run))
            checkNotNull(worker).start()
        } catch (failure: Exception) { startFailed(failure) }
        finally { synchronized(gate) { startFinished = true }; signal() }
    }

    private fun closeWhenStopped(close: () -> Unit, closeFailed: (Exception) -> Unit) {
        try {
            synchronized(gate) { while (!stopped) gate.wait() }
            close()
        } catch (failure: Exception) {
            synchronized(gate) { closeError = failure; closeFailed(failure) }
        } finally { synchronized(gate) { closeFinished = true }; signal() }
    }

    /** Called under gate. Invalidate logical access before waking the closer. */
    inline fun stop(invalidateAndReadTime: () -> Long) {
        if (stopped) return
        stopped = true
        val time = invalidateAndReadTime()
        stopDeadline = time + minOf(retirementTimeoutMs, Long.MAX_VALUE - time)
        gate.notifyAll()
    }

    fun retired(requireSuccessfulClose: Boolean = false, backendRetired: () -> Boolean): Boolean =
        startFinished && stopped && closeFinished && (!requireSuccessfulClose || closeError == null) &&
            worker?.isAlive != true && closer?.isAlive != true && backendRetired()

    fun retirementExpired(now: Long) = stopped && now >= stopDeadline

    fun nextDeadline(now: Long, activeDeadline: Long, retired: () -> Boolean): ConnectionDeadline = when {
        !stopped -> ConnectionDeadline.at(activeDeadline)
        closeError != null || retirementExpired(now) || retired() -> ConnectionDeadline.IDLE
        else -> ConnectionDeadline.at(stopDeadline)
    }

    fun retirementDeadline() = ConnectionDeadline.at(stopDeadline)
}
