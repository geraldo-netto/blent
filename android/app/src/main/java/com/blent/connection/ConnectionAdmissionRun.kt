package com.blent.connection

import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicReference
import kotlinx.coroutines.*
import kotlinx.coroutines.channels.Channel

/** Main-process composition: USB permission remains live throughout a single
 * isolated connection worker. Detached/stale metadata grants no TLS authority.
 * The retained scope outlives caller cancellation until actual cleanup succeeds. */
internal class ConnectionAdmissionRun(
    private val spec: ConnectionWorkerSpec,
    private val admissionFactory: (wake: () -> Unit) -> AccessoryAdmission,
    private val workerFactory: (ConnectionWorkerSpec, (ConnectionWorkerEvent) -> Unit) -> ConnectionWorker,
    private val report: (ConnectionWorkerEvent) -> Unit,
    dispatcher: CoroutineDispatcher = Dispatchers.Default,
    private val clock: () -> Long,
    nfcPort: ConnectionNfcPort? = null,
) : ConnectionWorker {
    private val scope = CoroutineScope(SupervisorJob() + dispatcher)
    private val gate = Any()
    private val state = AtomicInteger()
    private val stopping = AtomicBoolean()
    private val error = AtomicReference<Exception?>()
    private val wake = Channel<Unit>(Channel.CONFLATED)
    private val waitLimits = spec.waitLimits()
    private val completed = CompletableDeferred<Unit>()
    private var cleanup: Deferred<Unit>? = null
    @Volatile private var admission: AccessoryAdmission? = null
    @Volatile private var selected: AccessorySelection? = null
    @Volatile private var worker: ConnectionWorker? = null
    @Volatile private var execution: Deferred<Unit>? = null
    @Volatile private var uncertain = false
    @Volatile private var retired = false
    private var displayed: ConnectionResourceLease? = null
    private var cameraShown: ConnectionResourceLease? = null
    private var capture: ConnectionResourceLease? = null
    private val audioShown = arrayOfNulls<ConnectionResourceLease>(4)
    private val audioConsumers = arrayOfNulls<ConnectionResourceLease>(4)
    private val nfc: ConnectionNfcRelay = ConnectionNfcRelay(nfcPort, ::nfcSettled)

    private fun signal() { wake.trySend(Unit) }
    private fun current(): Boolean {
        if (stopping.get()) return false
        val selected = selected ?: return false
        return admission?.current(selected) == true
    }
    private fun failed(failure: Exception) { error.compareAndSet(null, failure); cancel() }
    override fun command(value: ConnectionWorkerCommand): Boolean {
        if (value is ConnectionWorkerCommand.CameraConsumerRetired) return cameraCleanup(value)
        if (value is ConnectionWorkerCommand.AudioConsumerRetired) return audioCleanup(value)
        if (!current()) return false
        return try { worker?.command(value) == true }
        catch (failure: Exception) { failed(failure); false }
    }
    private fun cameraCleanup(value: ConnectionWorkerCommand.CameraConsumerRetired): Boolean = synchronized(gate) {
        if (retired || capture != value.lease || cameraShown == value.lease) return@synchronized false
        try {
            (worker?.command(value) == true).also { if (it) capture = null }
        } catch (failure: Exception) { failed(failure); false }
    }
    private fun audioCleanup(value: ConnectionWorkerCommand.AudioConsumerRetired): Boolean = synchronized(gate) {
        val index = value.lease.key.resource.ordinal
        if (retired || audioConsumers[index] != value.lease || audioShown[index] == value.lease) return@synchronized false
        try {
            (worker?.command(value) == true).also { if (it) audioConsumers[index] = null }
        } catch (failure: Exception) { failed(failure); false }
    }
    private fun deliver(value: ConnectionWorkerEvent) = synchronized(gate) {
        if (nfcEvent(value)) return@synchronized
        if (!visible(value)) return@synchronized
        media(value)
        try { report(value) } catch (failure: Exception) { failed(failure) }
    }
    private fun nfcEvent(value: ConnectionWorkerEvent): Boolean {
        when (value) {
            is ConnectionWorkerEvent.NfcRoute -> {
                if (retired) return true
                val allowed = current()
                nfc.admit(value.route, allowed)
                if (!allowed) cancel()
            }
            is ConnectionWorkerEvent.NfcClosed -> { nfc.close(value.lease); nfcSettled() }
            else -> return false
        }
        return true
    }
    private fun nfcSettled(): Unit = synchronized(gate) {
        val lease = nfc.takeRetired() ?: return@synchronized
        try {
            if (worker?.command(ConnectionWorkerCommand.NfcConsumerRetired(lease)) != true && current()) {
                failed(IllegalStateException("USB NFC retirement command rejected"))
            }
        } catch (failure: Exception) { failed(failure) }
        signal()
    }
    private fun stopNfc() = synchronized(gate) { nfc.close(); nfcSettled() }
    private fun nfcRetired(): Boolean = synchronized(gate) { nfc.retired() }
    private fun media(value: ConnectionWorkerEvent) {
        when (value) {
            is ConnectionWorkerEvent.Audio -> audioMedia(value)
            is ConnectionWorkerEvent.Display -> displayed = value.route.lease
            is ConnectionWorkerEvent.DisplayClosed -> if (displayed == value.lease) displayed = null
            else -> cameraMedia(value)
        }
    }
    private fun cameraMedia(value: ConnectionWorkerEvent) {
        when (value) {
            is ConnectionWorkerEvent.CameraOffered -> cameraShown = value.offer.lease
            is ConnectionWorkerEvent.Camera -> { cameraShown = value.route.lease; capture = value.route.lease }
            is ConnectionWorkerEvent.CameraClosed -> if (cameraShown == value.lease) cameraShown = null
            else -> Unit
        }
    }
    private fun audioMedia(value: ConnectionWorkerEvent.Audio) {
        val index = value.lease.key.resource.ordinal
        when (value) {
            is ConnectionWorkerEvent.AudioOffered -> audioShown[index] = value.lease
            is ConnectionWorkerEvent.AudioRoute -> { audioShown[index] = value.lease; audioConsumers[index] = value.lease }
            is ConnectionWorkerEvent.AudioClosed -> if (audioShown[index] == value.lease) audioShown[index] = null
        }
    }
    private fun visible(value: ConnectionWorkerEvent): Boolean = when (value) {
        is ConnectionWorkerEvent.Trust, is ConnectionWorkerEvent.Ended,
        is ConnectionWorkerEvent.DisplayClosed, is ConnectionWorkerEvent.CameraClosed, is ConnectionWorkerEvent.AudioClosed -> true
        else -> worker != null && current()
    }
    private fun open() {
        if (stopping.get()) return
        uncertain = true
        admission = admissionFactory(::signal)
        uncertain = false
        if (stopping.get()) admission?.stop()
    }
    private fun select(owned: AccessoryAdmission) {
        if (worker != null || stopping.get()) return
        val selected = owned.takeReady() ?: return
        this.selected = selected
        check(owned.current(selected)) { "Accessory permission selection is no longer current" }
        uncertain = true
        val created = workerFactory(spec.copy(device = selected.encode()), ::deliver)
        worker = created
        uncertain = false
        if (!current()) { cancel(); return }
        execution = scope.async { if (current()) created.execute() }
            .also { it.invokeOnCompletion { signal() } }
    }
    private fun step(owned: AccessoryAdmission): Boolean {
        error.get()?.let { throw it }
        if (stopping.get()) return true
        owned.advance()
        owned.failure()?.let { throw it }
        check(!owned.terminationRequired()) { "Accessory native ownership requires process exit" }
        if (owned.retired()) { cancel(); return true }
        select(owned)
        if (selected != null && !current()) { cancel(); return true }
        val task = execution
        return task?.isCompleted == true
    }
    override suspend fun execute() {
        check(state.compareAndSet(0, 1)) { "Admission already executed or retired" }
        try {
            open()
            val owned = admission ?: return
            while (!step(owned)) waitWake()
            error.get()?.let { throw it }
            val task = execution
            if (task?.isCompleted == true && !stopping.get()) task.await()
        } finally {
            withContext(NonCancellable) {
                this@ConnectionAdmissionRun.cancel()
                try { settle() } catch (_: Exception) { /* Retained for explicit retire/retry. */ }
                state.set(2); completed.complete(Unit)
            }
        }
    }
    private fun revokeDisplay() = synchronized(gate) {
        val lease = displayed ?: return@synchronized
        displayed = null
        try { report(ConnectionWorkerEvent.DisplayClosed(lease)) }
        catch (failure: Exception) { error.compareAndSet(null, failure) }
    }
    private fun revokeCamera() = synchronized(gate) {
        val lease = cameraShown ?: return@synchronized
        cameraShown = null // Consumer proof is retained independently.
        try { report(ConnectionWorkerEvent.CameraClosed(lease)) }
        catch (failure: Exception) { error.compareAndSet(null, failure) }
    }
    private fun revokeAudio() = synchronized(gate) {
        for (resource in listOf(ConnectionManagement.Resource.MICROPHONE, ConnectionManagement.Resource.SPEAKERS)) {
            val index = resource.ordinal
            val lease = audioShown[index] ?: continue
            audioShown[index] = null // Retain consumers until actual completion.
            try { report(ConnectionWorkerEvent.AudioClosed(lease)) }
            catch (failure: Exception) { error.compareAndSet(null, failure) }
        }
    }
    override fun cancel() {
        stopping.set(true)
        try { admission?.stop() } catch (failure: Exception) { error.compareAndSet(null, failure) }
        try { worker?.cancel() } catch (failure: Exception) { error.compareAndSet(null, failure) }
        revokeDisplay(); revokeCamera(); revokeAudio(); stopNfc() // Request native stop before relaying synchronous settlement.
        execution?.cancel()
        signal()
    }
    private suspend fun waitWake() {
        val deadline = ConnectionDeadline.observe(admission as? ConnectionDeadlineSource)
        val fallback = ConnectionWait.fallback(waitLimits, stopping.get())
        val delay = ConnectionWait.delayMs(clock(), deadline, fallback)
        awaitConnectionWake(wake, delay)
    }
    private fun nativeCleanup(): Deferred<Unit> {
        val task = synchronized(gate) {
            val previous = cleanup
            if (previous != null && !previous.isCancelled) return previous
            scope.async<Unit>(start = CoroutineStart.LAZY) { worker?.retire() }.also {
                cleanup = it
                it.invokeOnCompletion { signal() }
            }
        }
        task.start()
        return task
    }
    private suspend fun settle() {
        if (retired) return
        check(!uncertain) { "Factory native ownership is unconfirmed" }
        val task = nativeCleanup()
        check(withTimeoutOrNull(spec.io.retirementTimeoutMs + 6000) { awaitRetirement(task); true } == true) {
            "Admission or connection retirement is unconfirmed"
        }
        retired = true
        scope.cancel(); wake.close()
    }
    private suspend fun awaitRetirement(task: Deferred<Unit>) {
        while (true) {
            admission?.advance()
            if (task.isCompleted) {
                task.await()
                if (execution?.isCompleted != false && admission?.retired() != false && nfcRetired()) return
            }
            waitWake()
        }
    }
    override suspend fun retire() {
        cancel()
        if (state.compareAndSet(0, 2)) completed.complete(Unit)
        check(withTimeoutOrNull(spec.io.retirementTimeoutMs + 6000) { completed.await(); true } == true) {
            "Admission reactor has not completed"
        }
        settle()
    }
}
