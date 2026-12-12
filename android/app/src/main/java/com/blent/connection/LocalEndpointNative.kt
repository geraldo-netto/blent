package com.blent.connection

/** Native adapter owns all partially created handles. Construction is lazy.
 * bind/accept/close may block and run only on retained native workers. close may
 * race bind/accept; late-created objects remain owned and must be closed too. */
internal interface LocalEndpointNative : ConnectionSetupLifetime {
    fun bind(): Int
    fun accept(): ConnectionIo
}

/** Prompt, serialized ownership contract; implementations retain native work.
 * Factories must retain uncertain partial construction if they throw. */
internal interface LocalEndpoint {
    fun advance(now: Long)
    fun admit(now: Long, acceptTimeoutMs: Long)
    fun port(): Int?
    fun takeIo(): ConnectionIo?
    fun stop(now: Long)
    fun failure(): Exception?
    fun retired(): Boolean
    fun quarantined(): Boolean
}

/** Prompt per-channel native supervision. Binding runs off the connection actor;
 * accept may wait idle until admission, then has its own absolute startup budget.
 * Stop is logical; ownership remains until both native workers and backend retire.
 * A timed-out or failed close never frees a sibling's or replacement's admission. */
internal class LocalEndpointOwner(
    private val native: LocalEndpointNative,
    private val startedAt: Long,
    private val limits: ConnectionRunLimits = ConnectionRunLimits(),
    private val wake: () -> Unit = {},
    threads: (String, Runnable) -> Thread = ::nativeWorkerThread,
) : LocalEndpoint, ConnectionDeadlineSource {
    private val gate = Object()
    private var previous = startedAt
    private var bound: Int? = null
    private var ready: ConnectionIo? = null
    private var accepted = false
    private var acceptBy: Long? = null
    private var error: Exception? = null

    private val workers = NativeWorkerPair(gate, limits.retirementTimeoutMs, threads, ::signal)

    init {
        time(startedAt)
        workers.start("blent-local-close", "blent-local-open", native::close, ::openNative,
            { synchronized(gate) { fail(it) } }, ::fail)
    }
    private fun time(now: Long) {
        require(now >= 0 && now >= previous && now <= Long.MAX_VALUE - maxOf(limits.ioTimeoutMs, limits.retirementTimeoutMs))
        previous = now
    }
    private fun signal() {
        try { wake() } catch (failure: Exception) { synchronized(gate) { fail(failure) } }
    }
    private fun fail(failure: Exception) {
        if (error == null) error = failure
        stopLocked()
    }
    private fun stopLocked() = workers.stop {
        bound = null; ready = null
        previous
    }
    private fun openNative() {
        try {
            synchronized(gate) { check(!workers.stopped) { "Local endpoint cancelled" } }
            val port = native.bind()
            require(port in 1..65535) { "Invalid local listener port" }
            synchronized(gate) {
                check(!workers.stopped) { "Local bind completed after cancellation" }
                bound = port
            }
            signal()
            val io = native.accept()
            synchronized(gate) {
                check(!workers.stopped) { "Local accept completed after cancellation" }
                ready = io; accepted = true
            }
        } catch (failure: Exception) { synchronized(gate) { fail(failure) } }
        finally { signal() }
    }
    override fun advance(now: Long) = synchronized(gate) {
        time(now)
        if (workers.stopped) return@synchronized
        val deadline = startupDeadline() ?: return@synchronized
        if (now >= deadline) fail(IllegalStateException("Local endpoint startup deadline expired"))
    }
    override fun admit(now: Long, acceptTimeoutMs: Long) = synchronized(gate) {
        time(now)
        check(!workers.stopped && bound != null && acceptBy == null)
        require(acceptTimeoutMs in 1..600_000 && acceptTimeoutMs <= Long.MAX_VALUE - now)
        acceptBy = now + acceptTimeoutMs
    }
    override fun port(): Int? = synchronized(gate) { bound }
    override fun takeIo(): ConnectionIo? = synchronized(gate) { ready.also { ready = null } }
    override fun stop(now: Long) { synchronized(gate) { time(now); stopLocked() }; signal() }
    override fun failure(): Exception? = synchronized(gate) { error ?: workers.closeError }
    override fun retired(): Boolean = synchronized(gate) {
        workers.retired(requireSuccessfulClose = true, backendRetired = native::retired)
    }
    override fun quarantined(): Boolean = synchronized(gate) {
        workers.stopped && !retired() && (workers.closeError != null || workers.retirementExpired(previous))
    }
    override fun nextDeadline(): ConnectionDeadline = synchronized(gate) {
        if (workers.stopped) {
            return@synchronized if (retired() || workers.closeError != null || workers.retirementExpired(previous))
                ConnectionDeadline.IDLE else workers.retirementDeadline()
        }
        startupDeadline()?.let(ConnectionDeadline::at) ?: ConnectionDeadline.IDLE
    }
    private fun startupDeadline(): Long? {
        if (accepted) return null
        return if (bound == null) startedAt + limits.ioTimeoutMs else acceptBy
    }
}
