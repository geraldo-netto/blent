package com.blent

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow

internal enum class NfcAvailability { UNSUPPORTED, DISABLED, ENABLED }

/** One discovered tag. [read] performs the bounded NDEF read off the main thread. */
internal fun interface NfcTagSource { fun read(): NfcOutcome }

/** Foreground reader registration owned by one resumed Activity. */
internal interface NfcReaderPort {
    fun availability(): NfcAvailability
    fun enable(onTag: (NfcTagSource) -> Unit)
    fun disable()
}

internal fun interface NfcSender { fun send(endpoint: NfcEndpoint, outcome: NfcOutcome): Boolean }

internal interface NfcAuthorization { var allowed: Boolean }

/** Schedules [action] after [delayMs]; the result cancels it. */
internal fun interface NfcTimer { fun schedule(delayMs: Long, action: () -> Unit): () -> Unit }

internal sealed class NfcPrompt {
    object Authorize : NfcPrompt()
    class Waiting(val seconds: Int) : NfcPrompt()
    object Sending : NfcPrompt()
    class Done(val message: String) : NfcPrompt()
}

/** T1667: one host request at a time. Only an attached reader with NFC enabled and
 * remembered sharing authorization registers reader mode; every other request
 * gets an explicit empty refusal. Generations fence stale callbacks, so a
 * replaced or finished request can never publish into its successor. */
internal class NfcReadOwner(
    private val authorization: NfcAuthorization,
    private val sender: NfcSender,
    private val timer: NfcTimer,
    private val io: (() -> Unit) -> Unit,
    private val main: (() -> Unit) -> Unit,
) {
    private enum class Phase { IDLE, PENDING, AUTHORIZE, READING, TAG_IO, SENDING }
    private class Registration(val port: NfcReaderPort, val request: NfcEndpoint) { var stopping = false }
    private val prompts = MutableStateFlow<NfcPrompt?>(null)
    val prompt: StateFlow<NfcPrompt?> = prompts
    private var phase = Phase.IDLE
    private var tagRefusal: NfcStatus? = null
    private var endpoint: NfcEndpoint? = null
    private var generation = 0L
    private var reader: NfcReaderPort? = null
    private var registered: Registration? = null
    private var cancelTimers: List<() -> Unit> = emptyList()

    /** A new request replaces an unfinished one without answering its old port. */
    @Synchronized fun offer(request: NfcEndpoint) {
        require(request.valid())
        if (!request.lifetime.active()) return
        retire()
        endpoint?.lifetime?.close()
        generation++
        endpoint = request
        phase = Phase.PENDING
        tagRefusal = null
        val current = generation
        // The host stops waiting after the request wait plus its 30 s launch margin.
        cancelTimers = listOf(timer.schedule((request.waitSeconds + 25) * 1000L) { expire(current) })
        evaluate()
    }

    /** A link cutoff withdraws only its own invitation, including any queued work. */
    @Synchronized fun withdraw(request: NfcEndpoint) {
        request.lifetime.close()
        if (endpoint !== request) return
        clearRequest()
    }

    @Synchronized fun attach(port: NfcReaderPort) { reader = port; evaluate() }

    /** Pausing retires reader mode; returning never silently restarts a read. */
    @Synchronized fun detach() {
        reader = null
        stopRead(NfcStatus.CANCELLED)
    }

    @Synchronized fun allow() {
        if (phase != Phase.AUTHORIZE || endpoint?.lifetime?.active() != true) return
        authorization.allowed = true
        phase = Phase.PENDING
        evaluate()
    }

    @Synchronized fun decline() {
        if (phase == Phase.AUTHORIZE) finish(NfcOutcome.Refused(NfcStatus.UNAUTHORIZED))
    }

    @Synchronized fun cancel() {
        if (phase == Phase.PENDING || phase == Phase.AUTHORIZE) finish(NfcOutcome.Refused(NfcStatus.CANCELLED))
        else stopRead(NfcStatus.CANCELLED)
    }

    /** Revocation applies immediately, including to an active read. */
    @Synchronized fun revoke() {
        authorization.allowed = false
        if (phase == Phase.AUTHORIZE) finish(NfcOutcome.Refused(NfcStatus.UNAUTHORIZED))
        else stopRead(NfcStatus.UNAUTHORIZED)
    }

    private fun stopRead(status: NfcStatus) {
        when (phase) {
            Phase.READING -> finish(NfcOutcome.Refused(status))
            Phase.TAG_IO -> if (tagRefusal != NfcStatus.UNAUTHORIZED) tagRefusal = status
            else -> Unit
        }
    }

    @Synchronized fun dismiss() { if (prompts.value is NfcPrompt.Done) prompts.value = null }

    private fun evaluate() {
        val port = reader ?: return
        if (phase != Phase.PENDING || registered != null || endpoint?.lifetime?.active() != true) return
        when (port.availability()) {
            NfcAvailability.UNSUPPORTED -> finish(NfcOutcome.Refused(NfcStatus.UNSUPPORTED))
            NfcAvailability.DISABLED -> finish(NfcOutcome.Refused(NfcStatus.DISABLED))
            NfcAvailability.ENABLED -> if (authorization.allowed) startReading(port) else authorize()
        }
    }

    private fun authorize() {
        phase = Phase.AUTHORIZE
        prompts.value = NfcPrompt.Authorize
    }

    private fun startReading(port: NfcReaderPort) {
        val request = checkNotNull(endpoint)
        if (!request.lifetime.begin()) return
        val current = generation
        phase = Phase.READING
        prompts.value = NfcPrompt.Waiting(request.waitSeconds)
        registered = Registration(port, request)
        try { port.enable { tag -> discovered(current, tag) } }
        catch (_: RuntimeException) { finish(NfcOutcome.Refused(NfcStatus.MALFORMED)); return }
        cancelTimers = cancelTimers + timer.schedule(request.waitSeconds * 1000L) {
            synchronized(this) { if (current == generation && phase == Phase.READING) finish(NfcOutcome.Refused(NfcStatus.TIMED_OUT)) }
        }
    }

    /** Reader callback thread: claim the read before IO so a second tag is ignored. */
    private fun discovered(current: Long, tag: NfcTagSource) {
        val request = synchronized(this) {
            if (current != generation || phase != Phase.READING) return
            val original = checkNotNull(endpoint)
            if (!original.lifetime.begin()) return
            phase = Phase.TAG_IO
            prompts.value = NfcPrompt.Sending
            retire()
            original
        }
        try {
            val outcome = try { tag.read() } catch (_: RuntimeException) { NfcOutcome.Refused(NfcStatus.MALFORMED) }
            val approved = beginTagDelivery(request, outcome) ?: return
            deliver(request, approved)
        } finally { request.lifetime.complete() }
    }

    /** Approval belongs to the handoff after tag I/O. Pausing or revoking before
     * that handoff replaces the result, while the tag callback stays retained. */
    @Synchronized private fun beginTagDelivery(request: NfcEndpoint, outcome: NfcOutcome): NfcOutcome? {
        if (endpoint !== request || phase != Phase.TAG_IO || !request.lifetime.active()) return null
        phase = Phase.SENDING
        val refusal = tagRefusal
        tagRefusal = null
        return refusal?.let { NfcOutcome.Refused(it) } ?: outcome
    }

    private fun finish(outcome: NfcOutcome) {
        val request = checkNotNull(endpoint)
        if (!request.lifetime.begin()) return
        retire()
        phase = Phase.SENDING
        prompts.value = NfcPrompt.Sending
        io { try { deliver(request, outcome) } finally { request.lifetime.complete() } }
    }

    private fun deliver(request: NfcEndpoint, outcome: NfcOutcome) {
        if (!request.lifetime.active()) return
        val delivered = sender.send(request, outcome)
        synchronized(this) {
            if (endpoint !== request || !request.lifetime.active()) return
            phase = Phase.IDLE
            endpoint = null
            prompts.value = NfcPrompt.Done(message(outcome, delivered))
            // The USB relay still owns a successfully acknowledged socket until
            // the host drains the final receipt and closes the original channel.
            if (!request.usb || !delivered) request.lifetime.close()
        }
    }

    private fun expire(current: Long) = synchronized(this) {
        if (current != generation || phase == Phase.TAG_IO || phase == Phase.SENDING) return@synchronized
        endpoint?.lifetime?.close()
        clearRequest()
    }

    private fun clearRequest() {
        phase = Phase.IDLE
        endpoint = null
        tagRefusal = null
        prompts.value = null
        retire()
    }

    private fun retire() {
        stopReader()
        cancelTimers.forEach { it() }
        cancelTimers = emptyList()
    }

    private fun stopReader() {
        val original = registered ?: return
        if (original.stopping) return
        original.stopping = true
        main { disabled(original) }
    }

    @Synchronized private fun disabled(original: Registration) {
        check(registered === original)
        original.port.disable()
        registered = null
        original.request.lifetime.complete()
        evaluate()
    }

    private fun message(outcome: NfcOutcome, delivered: Boolean): String = when {
        !delivered -> "The computer did not receive the NFC result."
        outcome is NfcOutcome.Read -> "Sent the tag to the computer."
        else -> "Told the computer: ${outcome.status.name.lowercase().replace('_', ' ')}."
    }
}
