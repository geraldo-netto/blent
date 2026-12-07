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
    private enum class Phase { IDLE, PENDING, AUTHORIZE, READING, SENDING }
    private class Registration(val port: NfcReaderPort) { var stopping = false }
    private val prompts = MutableStateFlow<NfcPrompt?>(null)
    val prompt: StateFlow<NfcPrompt?> = prompts
    private var phase = Phase.IDLE
    private var endpoint: NfcEndpoint? = null
    private var generation = 0L
    private var reader: NfcReaderPort? = null
    private var registered: Registration? = null
    private var cancelTimers: List<() -> Unit> = emptyList()

    /** A new request replaces an unfinished one without answering its old port. */
    @Synchronized fun offer(request: NfcEndpoint) {
        require(request.valid())
        retire()
        generation++
        endpoint = request
        phase = Phase.PENDING
        val current = generation
        // The host stops waiting after the request wait plus its 30 s launch margin.
        cancelTimers = listOf(timer.schedule((request.waitSeconds + 25) * 1000L) { expire(current) })
        evaluate()
    }

    @Synchronized fun attach(port: NfcReaderPort) { reader = port; evaluate() }

    /** Pausing retires reader mode; returning never silently restarts a read. */
    @Synchronized fun detach() {
        if (phase == Phase.READING) finish(NfcOutcome.Refused(NfcStatus.CANCELLED))
        reader = null
    }

    @Synchronized fun allow() {
        if (phase != Phase.AUTHORIZE) return
        authorization.allowed = true
        phase = Phase.PENDING
        evaluate()
    }

    @Synchronized fun decline() {
        if (phase == Phase.AUTHORIZE) finish(NfcOutcome.Refused(NfcStatus.UNAUTHORIZED))
    }

    @Synchronized fun cancel() {
        if (phase in setOf(Phase.PENDING, Phase.AUTHORIZE, Phase.READING)) finish(NfcOutcome.Refused(NfcStatus.CANCELLED))
    }

    /** Revocation applies immediately, including to an active read. */
    @Synchronized fun revoke() {
        authorization.allowed = false
        if (phase == Phase.READING || phase == Phase.AUTHORIZE) finish(NfcOutcome.Refused(NfcStatus.UNAUTHORIZED))
    }

    @Synchronized fun dismiss() { if (prompts.value is NfcPrompt.Done) prompts.value = null }

    private fun evaluate() {
        val port = reader ?: return
        if (phase != Phase.PENDING || registered != null) return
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
        val current = generation
        phase = Phase.READING
        prompts.value = NfcPrompt.Waiting(request.waitSeconds)
        registered = Registration(port)
        port.enable { tag -> discovered(current, tag) }
        cancelTimers = cancelTimers + timer.schedule(request.waitSeconds * 1000L) {
            synchronized(this) { if (current == generation && phase == Phase.READING) finish(NfcOutcome.Refused(NfcStatus.TIMED_OUT)) }
        }
    }

    /** Reader callback thread: claim the read before IO so a second tag is ignored. */
    private fun discovered(current: Long, tag: NfcTagSource) {
        synchronized(this) {
            if (current != generation || phase != Phase.READING) return
            phase = Phase.SENDING
            prompts.value = NfcPrompt.Sending
            stopReader()
            cancelTimers.forEach { it() }
            cancelTimers = emptyList()
        }
        val outcome = try { tag.read() } catch (_: RuntimeException) { NfcOutcome.Refused(NfcStatus.MALFORMED) }
        deliver(current, outcome)
    }

    private fun finish(outcome: NfcOutcome) {
        retire()
        phase = Phase.SENDING
        prompts.value = NfcPrompt.Sending
        val current = generation
        io { deliver(current, outcome) }
    }

    private fun deliver(current: Long, outcome: NfcOutcome) {
        val request = synchronized(this) { endpoint.takeIf { current == generation } } ?: return
        val delivered = sender.send(request, outcome)
        synchronized(this) {
            if (current != generation) return
            phase = Phase.IDLE
            endpoint = null
            prompts.value = NfcPrompt.Done(message(outcome, delivered))
        }
    }

    private fun expire(current: Long) = synchronized(this) {
        if (current != generation || phase == Phase.SENDING) return@synchronized
        retire()
        phase = Phase.IDLE
        endpoint = null
        prompts.value = null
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
        evaluate()
    }

    private fun message(outcome: NfcOutcome, delivered: Boolean): String = when {
        !delivered -> "The computer did not receive the NFC result."
        outcome is NfcOutcome.Read -> "Sent the tag to the computer."
        else -> "Told the computer: ${outcome.status.name.lowercase().replace('_', ' ')}."
    }
}
