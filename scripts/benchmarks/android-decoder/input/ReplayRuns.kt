package com.blent.benchmark

import java.util.concurrent.atomic.AtomicBoolean

/** Main-thread owner. Each Activity requests one replay. Worker cancellation is irreversible. */
internal class ReplayRuns {
    class Run {
        val active = AtomicBoolean(true)
        var offered = false
        var waiting: (() -> Unit)? = null
    }

    private var current: Run? = null
    private var worker: Run? = null

    fun open(): Run {
        current?.let(::cancel)
        return Run().also { current = it }
    }

    fun offer(run: Run, start: () -> Unit) {
        if (run !== current || run.offered || !run.active.get()) return
        run.offered = true
        run.waiting = start
        dispatch()
    }

    fun cancel(run: Run) {
        run.active.set(false)
        run.waiting = null
    }

    fun retire(run: Run, publish: () -> Unit) {
        if (worker !== run) return
        worker = null
        if (current === run) {
            current = null
            publish()
        }
        dispatch()
    }

    private fun dispatch() {
        if (worker != null) return
        val run = current ?: return
        val start = run.waiting ?: return
        run.waiting = null
        worker = run
        start()
    }
}
