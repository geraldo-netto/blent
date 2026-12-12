package com.blent.connection

import java.util.ArrayDeque

/** One native permission worker, one independent closer, bounded callback queue.
 * The main owner polls advance independently. No stop/callback performs native I/O.
 * Detach invalidates selection synchronously, before waking presentation/replacement. */
internal class AccessoryAdmissionOwner(
    private val backend: AccessoryAdmissionBackend,
    profile: AccessoryProfile,
    capacity: Int = 32,
    private val clock: () -> Long,
    private val nativeTimeoutMs: Long = 10000,
    private val permissionTimeoutMs: Long = 120000,
    private val retirementTimeoutMs: Long = 5000,
    private val wake: () -> Unit = {},
    threads: (String, Runnable) -> Thread = ::nativeWorkerThread,
) : AccessoryAdmission, ConnectionDeadlineSource {
    private val gate = Object()
    private val selection = AccessorySelectionOwner(profile, capacity)
    private val commands = ArrayDeque<() -> Unit>()
    private var ready: AccessorySelection? = null
    private var accepted = false
    private var error: Exception? = null
    private var lastTime = clock()
    private var deadline = 0L
    private var nativeDeadline = Long.MAX_VALUE

    private val workers = NativeWorkerPair(gate, retirementTimeoutMs, threads, ::signal)

    init {
        require(nativeTimeoutMs in 1..60000 && retirementTimeoutMs in 1..60000)
        require(permissionTimeoutMs in 1..600000)
        require(lastTime in 0..Long.MAX_VALUE - 600000)
        deadline = lastTime + nativeTimeoutMs
        workers.start("blent-permission-close", "blent-permission", backend::close, ::runNative, ::fail)
    }
    private fun now(): Long = clock().also {
        require(it in lastTime..Long.MAX_VALUE - 600000) { "Invalid admission clock" }
        lastTime = it
    }
    private fun signal() {
        try { wake() } catch (failure: Exception) { synchronized(gate) { failLocked(failure) } }
    }
    private fun failLocked(failure: Exception) { if (error == null) error = failure; stopLocked() }
    private fun fail(failure: Exception) { synchronized(gate) { failLocked(failure) }; signal() }
    private fun live() { check(!workers.stopped) { "Accessory admission stopped" }; check(now() < minOf(deadline, nativeDeadline)) { "Accessory admission deadline" } }
    private fun stopLocked() = workers.stop {
        selection.invalidate(); ready = null; commands.clear()
        try { now() } catch (failure: Exception) { if (error == null) error = failure; lastTime }
    }
    override fun stop() { synchronized(gate) { stopLocked() }; signal() }
    private fun dispatch(command: () -> Unit) {
        synchronized(gate) {
            if (workers.stopped) return
            if (commands.size == 32) { failLocked(IllegalStateException("Accessory callback backlog")); return }
            commands.addLast(command); gate.notifyAll()
        }
    }
    private fun runNative() {
        try {
            synchronized(gate) { live() }
            backend.start(::dispatch, ::confirm, ::stop)
            select()
            while (true) {
                val command = synchronized(gate) {
                    while (!workers.stopped && commands.isEmpty()) gate.wait()
                    if (workers.stopped) null else commands.removeFirst()
                } ?: return
                nativeCall(command)
            }
        } catch (failure: Exception) { fail(failure) }
        finally { signal() }
    }
    private fun select() {
        synchronized(gate) { live() }
        val snapshot = backend.snapshot()
        val chosen = synchronized(gate) { live(); selection.select(snapshot) }
        val permitted = backend.permitted(chosen)
        synchronized(gate) { live() }
        if (permitted) confirm(chosen, backend.snapshot(), true)
        else {
            synchronized(gate) { live(); deadline = now() + permissionTimeoutMs }
            nativeCall { backend.request(chosen) }
        }
    }
    private fun nativeCall(action: () -> Unit) {
        synchronized(gate) { live(); nativeDeadline = minOf(deadline, now() + nativeTimeoutMs) }
        signal()
        synchronized(gate) { live() }
        action()
        synchronized(gate) { live(); nativeDeadline = Long.MAX_VALUE }
    }
    private fun confirm(value: AccessorySelection, snapshot: List<AccessoryDescription>, permitted: Boolean) {
        try {
            synchronized(gate) {
                if (workers.stopped || accepted || !selection.current(value)) return
                live()
                checkNotNull(selection.confirm(value, snapshot, permitted)) { "Accessory permission denied or device changed" }
                accepted = true; ready = value; deadline = Long.MAX_VALUE
            }
        } catch (failure: Exception) { fail(failure) }
        signal()
    }
    override fun advance() {
        try {
            val failure = backend.failure()
            synchronized(gate) {
                val time = now()
                if (failure != null) failLocked(failure)
                if (!workers.stopped && time >= minOf(deadline, nativeDeadline)) failLocked(IllegalStateException("Accessory admission deadline"))
            }
        } catch (failure: Exception) { fail(failure) }
    }
    override fun takeReady(): AccessorySelection? = synchronized(gate) { ready.also { ready = null } }
    override fun current(selection: AccessorySelection): Boolean = synchronized(gate) { !workers.stopped && this.selection.current(selection) }
    override fun failure(): Exception? = synchronized(gate) { error ?: workers.closeError }
    override fun retired(): Boolean = synchronized(gate) { workers.retired(backendRetired = backend::retired) }
    override fun terminationRequired(): Boolean = synchronized(gate) {
        workers.closeError != null || (workers.retirementExpired(lastTime) && !retired())
    }
    override fun nextDeadline(): ConnectionDeadline = synchronized(gate) {
        workers.nextDeadline(lastTime, minOf(deadline, nativeDeadline), ::retired)
    }
}
