package com.blent.connection

/** Portable T888 supervision; never opens native resources or persists trust. */
internal class ConnectionRuntimeOwner(
    private val setup: ConnectionSetup,
    private val factory: ConnectionRunFactory,
    private val clock: () -> Long,
) : ConnectionRuntime, LocalMediaProjection, LocalNfcProjection, ConnectionDeadlineSource {
    private var runner: ConnectionRun? = null
    private var approval: ConnectionApproval? = null
    private var attempted = false
    private var stopped = false
    private var uncertain = false
    private var previous = 0L
    private var error: Exception? = null
    private val guarded = RuntimeEndpoints(this)
    private var dispatching = false

    private inline fun <T> dispatch(operation: () -> T): T {
        val previousDispatch = dispatching
        dispatching = true
        return try { operation() } finally { dispatching = previousDispatch }
    }

    private fun endpointLive(): Boolean {
        if (!dispatching) { time(); return live() }
        if (stopped) return false
        return approval?.let(setup::current) == true
    }

    private fun time(): Long = try {
        clock().also { require(it in previous..Long.MAX_VALUE - 60000); previous = it }
    } catch (failure: Exception) { fail(failure); previous }

    private fun fail(failure: Exception) {
        if (error == null) error = failure
        stopAt(previous)
    }
    private fun stopAt(now: Long) {
        if (stopped) return
        stopped = true
        try { runner?.let { dispatch { it.stop(now) } } } catch (failure: Exception) { uncertain = true; if (error == null) error = failure }
        try { setup.stop() } catch (failure: Exception) { uncertain = true; if (error == null) error = failure }
    }
    override fun advance() {
        val now = time()
        try {
            setup.advance()
            setup.failure()?.let { fail(it) }
            if (setup.retired() || setup.terminationRequired()) stopAt(now)
            install()
            live()
            runner?.let { dispatch { it.advance(now) } }
            runner?.failure()?.let { fail(it) }
            if (runner?.retired() == true) stopAt(now)
        } catch (failure: Exception) { fail(failure) }
    }
    private fun install() {
        if (stopped || attempted) return
        val ready = setup.takeReady() ?: return
        ConnectionWindow.validate(ready.capacity)
        require(ready.approval.ticket.epoch > 0)
        if (!setup.current(ready.approval)) { stopAt(previous); return }
        attempted = true
        approval = ready.approval
        // Set uncertainty before entering user construction; only a returned
        // retained owner establishes where actual retirement can be observed.
        uncertain = true
        runner = factory.create(ConnectionRunInput(ready, endpoints()))
        uncertain = false
    }
    private fun live(): Boolean {
        if (stopped) return false
        val selected = approval ?: return false
        if (setup.current(selected)) return true
        stopAt(previous)
        return false
    }
    internal fun admission(lease: ConnectionResourceLease): Boolean {
        return endpointLive() && approval?.ticket == lease.connection
    }
    internal fun endpointTime(now: Long): Long {
        val current = if (dispatching) previous else time()
        require(now in 0..current) { "Endpoint timestamp is outside the runtime clock" }
        return current
    }
    internal fun retained(lease: ConnectionResourceLease): ConnectionEndpoints {
        require(approval?.ticket == lease.connection) { "Foreign connection lease" }
        return checkNotNull(raw()) { "No resource session installed" }
    }
    internal fun raw(): ConnectionEndpoints? = runner?.endpoints()
    internal fun endpointEvent(): ConnectionSessionEvent? {
        val allowed = endpointLive()
        if (dispatching && !allowed && !stopped) return null
        val endpoints = raw() ?: return null
        repeat(36) {
            val event = endpoints.nextEvent() ?: return null
            if (eventLease(event).connection == approval?.ticket && (allowed || terminal(event))) return event
        }
        return null
    }
    private fun terminal(event: ConnectionSessionEvent): Boolean =
        event is ConnectionSessionEvent.State && event.state != ConnectionResourceState.ADMITTED

    private fun eventLease(event: ConnectionSessionEvent): ConnectionResourceLease = when (event) {
        is ConnectionSessionEvent.Offered -> event.lease
        is ConnectionSessionEvent.Readable -> event.lease
        is ConnectionSessionEvent.State -> event.lease
    }
    override fun command(command: ConnectionWorkerCommand): Boolean {
        time()
        val accepted = when (command) {
            is ConnectionWorkerCommand.Decide -> !stopped && setup.decide(command.ticket, command.approved, command.remember)
            is ConnectionWorkerCommand.Revoke -> setup.revoke(command.peer)
            is ConnectionWorkerCommand.ConsentMedia -> dispatch { mediaCommand(command) }
            is ConnectionWorkerCommand.NfcConsumerRetired -> dispatch { nfcRetired(command.lease) }
        }
        live()
        return accepted
    }
    private fun nfcRetired(lease: ConnectionResourceLease): Boolean {
        if (approval?.ticket != lease.connection) return false
        return (runner as? LocalNfcControl)?.nfcConsumerRetired(lease, previous) == true
    }
    private fun <T : LocalLeaseMetadata> guardedRead(resource: ConnectionManagement.Resource, admitted: Boolean, read: () -> T?): T? {
        time()
        if (!live()) return null
        val value = dispatch(read) ?: return null
        val lease = value.lease
        if (lease.key.resource != resource || lease.connection != approval?.ticket) return null
        return value.takeIf { !admitted || raw()?.current(lease) == true }
    }
    override fun nfc(): LocalNfcRoute? = guardedRead(ConnectionManagement.Resource.NFC, true) {
        (runner as? LocalNfcProjection)?.nfc()
    }
    private fun mediaCommand(value: ConnectionWorkerCommand.ConsentMedia): Boolean {
        if (approval?.ticket != value.lease.connection) return false
        val control = runner as? LocalMediaControl ?: return false
        return when (value) {
            is ConnectionWorkerCommand.MediaChoice -> live() && control.choose(value.lease, value.choice, previous)
            is ConnectionWorkerCommand.MediaPermission -> live() && permission(control, value)
            // Cleanup belongs to the retained original owner after logical stop.
            is ConnectionWorkerCommand.MediaConsumerRetired -> control.consumerRetired(value.lease, previous)
        }
    }
    override fun offered(resource: ConnectionManagement.Resource): MediaOffer? = guardedRead(resource, false) {
        (runner as? LocalMediaProjection)?.offered(resource)
    }
    override fun mediaRoute(resource: ConnectionManagement.Resource): MediaRoute? = guardedRead(resource, true) {
        (runner as? LocalMediaProjection)?.mediaRoute(resource)
    }
    private fun permission(control: LocalMediaControl, value: ConnectionWorkerCommand.MediaPermission): Boolean {
        val prompt = control.pending(value.lease.key.resource) ?: return false
        if (prompt.lease != value.lease) return false
        return control.permissionResult(prompt, value.granted, value.choice, previous)
    }
    override fun poll(): ConnectionWorkerEvent? {
        time(); live()
        repeat(32) {
            val event = setup.poll() ?: return null
            if (event is ConnectionWorkerEvent.Ended) stopAt(previous)
            if (visible(event)) return event
        }
        return null
    }
    private fun visible(event: ConnectionWorkerEvent): Boolean = when (event) {
        is ConnectionWorkerEvent.Pairing, is ConnectionWorkerEvent.Peer -> !stopped
        is ConnectionWorkerEvent.State -> !stopped || event.phase == ConnectionWorkerPhase.CLOSING
        is ConnectionWorkerEvent.SavedComputers -> false
        is ConnectionWorkerEvent.Trust, is ConnectionWorkerEvent.Ended -> true
        is ConnectionWorkerEvent.Media -> false // Only guarded runner snapshots publish media.
    }
    override fun display(): LocalDisplayRoute? = guardedRead(ConnectionManagement.Resource.DISPLAY, true) { runner?.display() }
    override fun endpoints(): ConnectionEndpoints = guarded
    override fun stop() { stopAt(time()) }
    override fun failure(): Exception? = error ?: setup.failure() ?: runner?.failure()
    override fun retired(): Boolean = stopped && !uncertain && setup.retired() && (runner?.retired() != false)
    override fun terminationRequired(): Boolean = uncertain || setup.terminationRequired() || runner?.terminationRequired() == true
    override fun nextDeadline(): ConnectionDeadline {
        val selected = runner
        val installed = if (selected == null) ConnectionDeadline.IDLE else ConnectionDeadline.observe(selected as? ConnectionDeadlineSource)
        var deadline = ConnectionDeadline.observe(setup as? ConnectionDeadlineSource).combine(installed)
        if (uncertain) deadline = deadline.combine(ConnectionDeadline.UNKNOWN)
        return deadline
    }
}
