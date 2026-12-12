package com.blent.connection

import java.util.concurrent.atomic.AtomicReference
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.channels.ReceiveChannel
import kotlinx.coroutines.selects.onTimeout
import kotlinx.coroutines.selects.select
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull

/** Coroutine adapter for ConnectionWait's 0..1000 ms policy. Borrows the actor's
 * conflated hint channel only until this wait settles; no native retirement is
 * implied. A due (zero) wait never consumes a retained hint. */
@OptIn(ExperimentalCoroutinesApi::class)
internal suspend fun awaitConnectionWake(wake: ReceiveChannel<Unit>, delayMs: Long) {
    require(delayMs in 0..1000)
    if (delayMs == 0L) return
    select<Unit> {
        wake.onReceive { }
        onTimeout(delayMs) { }
    }
}

/** Owns one actor execution and its wake hints. Native retirement and wake
 * closure belong to the enclosing owner, including settlement after execution. */
internal class ConnectionReactor(
    private val clock: () -> Long,
    private val waitLimits: ConnectionWaitLimits,
    private val stopping: () -> Boolean,
) {
    private enum class State { NEW, RUNNING, RETIRED }

    private val state = AtomicReference(State.NEW)
    private val wake = Channel<Unit>(Channel.CONFLATED)
    private val completed = CompletableDeferred<Unit>()

    fun signal() { wake.trySend(Unit) }
    fun closeWake() { wake.close() }
    fun retired() = state.get() == State.RETIRED

    suspend fun waitWake(source: ConnectionDeadlineSource?) {
        val deadline = ConnectionDeadline.observe(source)
        val fallback = ConnectionWait.fallback(waitLimits, stopping())
        awaitConnectionWake(wake, ConnectionWait.delayMs(clock(), deadline, fallback))
    }

    suspend fun <T : Any> execute(
        duplicateMessage: String,
        prepare: () -> T?,
        step: (T) -> Boolean,
        wait: suspend (T) -> Unit,
        finish: suspend () -> Unit,
        afterStep: suspend () -> Unit = {},
        close: () -> Unit = {},
    ) {
        check(state.compareAndSet(State.NEW, State.RUNNING)) { duplicateMessage }
        try {
            val owned = prepare() ?: return
            while (!step(owned)) wait(owned)
            afterStep()
        } finally {
            withContext(NonCancellable) {
                try { finish() }
                finally {
                    state.set(State.RETIRED)
                    close()
                    completed.complete(Unit)
                }
            }
        }
    }

    suspend fun awaitRetirement(timeoutMs: Long, timeoutMessage: String) {
        if (state.compareAndSet(State.NEW, State.RETIRED)) completed.complete(Unit)
        check(withTimeoutOrNull(timeoutMs) { completed.await(); true } == true) { timeoutMessage }
    }
}
