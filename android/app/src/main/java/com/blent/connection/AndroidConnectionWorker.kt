package com.blent.connection

import android.os.SystemClock
import java.util.concurrent.atomic.AtomicBoolean

import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.withTimeoutOrNull

/** Authenticated setup supplies the ticket/window; media consent remains owned
 * by its resource controller. No media device opens during composition. */
internal fun tabletConnectionRun(spec: ConnectionWorkerSpec, ready: ConnectionSetupReady, wake: () -> Unit,
    localEndpoints: (TabletSession) -> ConnectionEndpoints): ConnectionRun {
    val session = TabletSession(ready.approval.ticket, spec.session.copy(capacity = ready.capacity), ConnectionManagement.CAPABILITY_MASK)
    return ConnectionLocalRun(ConnectionSessionRunner(session, ready.io, spec.io),
        ConnectionLocalResources(localEndpoints(session), ready.capacity, spec.io, cameraAuthority = session, audioAuthority = session, microphoneAuthority = session, wake = wake, nfcAuthority = session))
}

/** One connection-process actor. Native opening, crypto and storage belong to
 * setup's retained workers; callbacks only wake this serialized control loop. */
internal class AndroidConnectionWorker(
    private val spec: ConnectionWorkerSpec,
    private val setup: (current: () -> Boolean, wake: () -> Unit) -> ConnectionSetup,
    private val report: (ConnectionWorkerEvent) -> Unit,
    private val clock: () -> Long = SystemClock::elapsedRealtime,
    runner: ConnectionRunFactory? = null,
) : ConnectionWorker {
    private val stopping = AtomicBoolean()
    private val reactor = ConnectionReactor(clock, spec.waitLimits(), stopping::get)
    private val runner = runner ?: ConnectionRunFactory { input ->
        tabletConnectionRun(spec, input.ready, ::signal) { input.endpoints }
    }
    private val commands = Channel<ConnectionWorkerCommand>(32)
    private var displayed: LocalDisplayRoute? = null
    private var nfcRoute: LocalNfcRoute? = null
    private val publications = ConsentMediaLease.resources.associateWith { ConsentMediaPublication(report) }
    @Volatile private var runtime: ConnectionRuntime? = null
    @Volatile private var uncertain = false
    @Volatile private var retirementError: Exception? = null

    private fun signal() = reactor.signal()
    private fun current(): Boolean = !stopping.get()
    override fun command(value: ConnectionWorkerCommand): Boolean =
        (current() || value.isConsumerRetirement()) && !reactor.retired() &&
            commands.trySend(value).isSuccess.also { if (it) signal() }
    override fun cancel() { stopping.set(true); signal() }

    private fun create() {
        if (!current()) return
        uncertain = true
        val authority = setup(::current, ::signal)
        runtime = ConnectionRuntimeOwner(authority, runner, clock)
        uncertain = false
        if (!current()) checkNotNull(runtime).stop()
    }
    override suspend fun execute() = reactor.execute(
        duplicateMessage = "Connection worker already executed or retired",
        prepare = { create(); runtime },
        step = ::step,
        wait = ::waitWake,
        finish = ::finish,
        close = { commands.close(); reactor.closeWake() },
    )
    private fun controls(owned: ConnectionRuntime) {
        repeat(32) {
            val command = commands.tryReceive().getOrNull() ?: return
            if (current() || command.isConsumerRetirement()) owned.command(command)
        }
    }
    private fun events(owned: ConnectionRuntime) {
        repeat(32) {
            val event = owned.poll() ?: return
            // Service publishes execution Ended after this worker's retirement.
            if (event !is ConnectionWorkerEvent.Ended) report(event)
        }
    }
    private fun step(owned: ConnectionRuntime): Boolean {
        if (!current()) { owned.stop(); return true }
        controls(owned)
        owned.advance()
        events(owned)
        display(owned)
        media(owned)
        nfc(owned)
        owned.failure()?.let { throw it }
        check(!owned.terminationRequired()) { "Connection native ownership requires process exit" }
        return owned.retired()
    }
    private fun display(owned: ConnectionRuntime) {
        val selected = owned.display()
        if (selected == displayed) return
        displayed?.let { report(ConnectionWorkerEvent.DisplayClosed(it.lease)) }
        displayed = selected
        selected?.let { report(ConnectionWorkerEvent.Display(it)) }
    }
    private fun media(owned: ConnectionRuntime) {
        val projection = owned as? LocalMediaProjection
        for ((resource, publication) in publications) {
            publication.update(projection?.offered(resource), projection?.mediaRoute(resource))
        }
    }
    private fun nfc(owned: ConnectionRuntime) {
        val selected = (owned as? LocalNfcProjection)?.nfc()
        if (selected == nfcRoute) return
        val previous = nfcRoute
        nfcRoute = selected
        previous?.let { report(ConnectionWorkerEvent.NfcClosed(it.lease)) }
        selected?.let { report(ConnectionWorkerEvent.NfcRoute(it)) }
    }
    private suspend fun waitWake(owned: ConnectionRuntime) =
        reactor.waitWake(owned as? ConnectionDeadlineSource)
    private suspend fun cleanup(owned: ConnectionRuntime): Boolean {
        owned.stop()
        val result = withTimeoutOrNull(spec.io.retirementTimeoutMs) {
            while (true) {
                controls(owned); owned.advance(); events(owned); display(owned); media(owned); nfc(owned)
                if (owned.terminationRequired()) return@withTimeoutOrNull false
                if (owned.retired()) return@withTimeoutOrNull true
                waitWake(owned)
            }
            @Suppress("UNREACHABLE_CODE") false
        }
        return result == true
    }
    private suspend fun finish() {
        cancel()
        try {
            val owned = runtime
            check(!uncertain && (owned == null || cleanup(owned))) { "Connection native retirement is unconfirmed" }
        } catch (failure: Exception) { retirementError = failure }
    }
    override suspend fun retire() {
        cancel()
        reactor.awaitRetirement(spec.io.retirementTimeoutMs + spec.timerMs, "Connection actor has not retired")
        retirementError?.let { throw it }
    }
}
