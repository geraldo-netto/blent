package com.blent

import org.junit.Assert.*
import org.junit.Test

/** T1667: availability, authorization, reader retirement and stale-callback fencing. */
class NfcReadOwnerTest {
    private class Reader(var availability: NfcAvailability = NfcAvailability.ENABLED) : NfcReaderPort {
        var enabled = 0; var disabled = 0; var onTag: ((NfcTagSource) -> Unit)? = null
        override fun availability() = availability
        override fun enable(onTag: (NfcTagSource) -> Unit) { enabled++; this.onTag = onTag }
        override fun disable() { disabled++ }
        val active get() = enabled > disabled
    }
    private class Authorization(override var allowed: Boolean = false) : NfcAuthorization
    private class Timers : NfcTimer {
        val pending = mutableListOf<Pair<Long, () -> Unit>>()
        override fun schedule(delayMs: Long, action: () -> Unit): () -> Unit {
            val entry = delayMs to action
            pending += entry
            return { pending.remove(entry) }
        }
        fun fire(delayMs: Long) = pending.filter { it.first == delayMs }.forEach { it.second() }
    }
    private val sent = mutableListOf<Pair<NfcEndpoint, NfcOutcome>>()
    private val timers = Timers()
    private val authorization = Authorization()
    private var acknowledged = true
    private val owner = NfcReadOwner(authorization, { endpoint, outcome -> sent += endpoint to outcome; acknowledged },
        timers, { it() }, { it() })
    private fun endpoint(byte: Char = 'a', wait: Int = 30) = NfcEndpoint(byte.toString().repeat(64), 4000, wait)
    private fun read() = NfcOutcome.Read(NfcTag(byteArrayOf(1), NfcWire.NDEF_TECHNOLOGY, listOf(NfcRecord(1, byteArrayOf(0x54), ByteArray(0), byteArrayOf(2)))))
    private fun statuses() = sent.map { it.second.status }

    @Test fun t1667UnsupportedAndDisabledReadersAnswerExplicitlyWithoutRegistration() {
        for (availability in listOf(NfcAvailability.UNSUPPORTED, NfcAvailability.DISABLED)) {
            val reader = Reader(availability)
            owner.attach(reader)
            owner.offer(endpoint())
            assertEquals(0, reader.enabled)
            owner.detach()
        }
        assertEquals(listOf(NfcStatus.UNSUPPORTED, NfcStatus.DISABLED), statuses())
        assertTrue(sent.all { it.second is NfcOutcome.Refused })
    }

    @Test fun t1667UnauthorizedTabletPromptsAndDeclineSendsNoData() {
        val reader = Reader()
        owner.attach(reader)
        owner.offer(endpoint())
        assertSame(NfcPrompt.Authorize, owner.prompt.value)
        assertEquals(0, reader.enabled)
        owner.decline()
        assertEquals(listOf(NfcStatus.UNAUTHORIZED), statuses())
        assertFalse(authorization.allowed)
        assertTrue(owner.prompt.value is NfcPrompt.Done)
        owner.dismiss()
        assertNull(owner.prompt.value)
    }

    @Test fun t1667AllowIsRememberedAndOneTagRetiresTheReader() {
        val reader = Reader()
        owner.attach(reader)
        owner.offer(endpoint())
        owner.allow()
        assertTrue(authorization.allowed)
        assertTrue(owner.prompt.value is NfcPrompt.Waiting)
        val callback = checkNotNull(reader.onTag)
        callback { read() }
        callback { error("T1667 second tag was read") }
        assertEquals(1, reader.disabled)
        assertEquals(listOf(NfcStatus.READ), statuses())
        owner.offer(endpoint('b'))
        assertEquals("remembered authorization skips the prompt", 2, reader.enabled)
        checkNotNull(reader.onTag).invoke { NfcOutcome.Refused(NfcStatus.NOT_NDEF) }
        assertEquals(listOf(NfcStatus.READ, NfcStatus.NOT_NDEF), statuses())
        assertFalse(reader.active)
    }

    @Test fun t1667TimeoutCancellationPauseAndRevocationRetireTheReader() {
        authorization.allowed = true
        val reader = Reader()
        owner.attach(reader)
        owner.offer(endpoint(wait = 5))
        timers.fire(5_000)
        owner.offer(endpoint('b'))
        owner.cancel()
        owner.offer(endpoint('c'))
        owner.detach()
        owner.attach(reader)
        assertEquals("T1667 resume restarted a cancelled read", 3, reader.enabled)
        owner.offer(endpoint('d'))
        owner.revoke()
        assertFalse(authorization.allowed)
        assertEquals(listOf(NfcStatus.TIMED_OUT, NfcStatus.CANCELLED, NfcStatus.CANCELLED, NfcStatus.UNAUTHORIZED), statuses())
        assertEquals(reader.enabled, reader.disabled)
        owner.offer(endpoint('e'))
        assertSame(NfcPrompt.Authorize, owner.prompt.value)
        owner.revoke()
        assertEquals(NfcStatus.UNAUTHORIZED, statuses().last())
    }

    @Test fun t2067ReplacementWaitsForOriginalReaderDisable() {
        authorization.allowed = true
        val dispatch = ArrayDeque<() -> Unit>()
        val reader = Reader()
        val delayed = NfcReadOwner(authorization, { _, _ -> true }, timers, { it() }, { dispatch.add(it) })
        delayed.attach(reader)
        delayed.offer(endpoint('a'))
        delayed.offer(endpoint('b'))
        assertEquals(1, reader.enabled)
        assertEquals(0, reader.disabled)
        dispatch.removeFirst().invoke()
        assertEquals(1, reader.disabled)
        assertEquals(2, reader.enabled)
        assertTrue(reader.active)
    }

    @Test fun t1667StaleCallbacksCannotPublishIntoAReplacement() {
        authorization.allowed = true
        val reader = Reader()
        owner.attach(reader)
        owner.offer(endpoint('a'))
        val stale = checkNotNull(reader.onTag)
        owner.offer(endpoint('b'))
        stale { read() }
        assertTrue("T1667 stale callback published", sent.isEmpty())
        assertTrue(owner.prompt.value is NfcPrompt.Waiting)
        checkNotNull(reader.onTag).invoke { read() }
        assertEquals("b".repeat(64), sent.single().first.token)
    }

    @Test fun t2022ClosedInvitationCannotAuthorizeOrOpenReader() {
        val reader = Reader()
        val request = NfcEndpoint("a".repeat(64), 4000, 30, usb = true)
        owner.attach(reader)
        owner.offer(request)
        assertSame(NfcPrompt.Authorize, owner.prompt.value)
        request.lifetime.close()
        owner.allow()
        owner.withdraw(request)
        owner.offer(request)
        assertFalse(authorization.allowed)
        assertEquals(0, reader.enabled)
        assertNull(owner.prompt.value)
        assertTrue(sent.isEmpty())
    }

    @Test fun t2022FailedReaderSetupStillSettlesTheOriginalRegistration() {
        authorization.allowed = true
        var disabled = 0
        owner.attach(object : NfcReaderPort {
            override fun availability() = NfcAvailability.ENABLED
            override fun enable(onTag: (NfcTagSource) -> Unit) { error("fixture enable failed after exposure") }
            override fun disable() { disabled++ }
        })
        val request = endpoint()
        owner.offer(request)
        assertEquals(1, disabled)
        assertEquals(listOf(NfcStatus.MALFORMED), statuses())
        assertTrue(request.lifetime.retired())
    }

    @Test fun t1667UnattachedRequestWaitsThenExpiresWithoutAnswer() {
        owner.offer(endpoint())
        assertNull(owner.prompt.value)
        timers.fire(55_000)
        owner.attach(Reader())
        assertTrue(sent.isEmpty())
        owner.cancel(); owner.allow(); owner.decline()
        assertTrue(sent.isEmpty())
    }

    @Test fun t1667ReaderFailureAndLostHostAreReported() {
        authorization.allowed = true
        acknowledged = false
        val reader = Reader()
        owner.attach(reader)
        owner.offer(endpoint())
        checkNotNull(reader.onTag).invoke { throw IllegalStateException("broken tag") }
        assertEquals(listOf(NfcStatus.MALFORMED), statuses())
        assertEquals("The computer did not receive the NFC result.", (owner.prompt.value as NfcPrompt.Done).message)
        acknowledged = true
        owner.offer(endpoint('b'))
        owner.cancel()
        assertEquals("Told the computer: cancelled.", (owner.prompt.value as NfcPrompt.Done).message)
        assertTrue(runCatching { owner.offer(NfcEndpoint("short", 1, 30)) }.isFailure)
    }
}
