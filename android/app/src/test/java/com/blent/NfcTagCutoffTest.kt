package com.blent

import org.junit.Assert.*
import org.junit.Test

class NfcTagCutoffTest {
    private class Reader : NfcReaderPort {
        var callback: ((NfcTagSource) -> Unit)? = null
        override fun availability() = NfcAvailability.ENABLED
        override fun enable(onTag: (NfcTagSource) -> Unit) { callback = onTag }
        override fun disable() = Unit
    }
    private val reader = Reader()
    private val sent = mutableListOf<NfcOutcome>()
    private val owner = NfcReadOwner(object : NfcAuthorization { override var allowed = true },
        { _, outcome -> sent += outcome; true }, { _, _ -> {} }, { it() }, { it() })

    private fun readAtCutoff(cutoff: () -> Unit): NfcOutcome {
        owner.attach(reader)
        owner.offer(NfcEndpoint("a".repeat(64), 10000, 30))
        checkNotNull(reader.callback).invoke {
            cutoff()
            val record = NfcRecord(5, byteArrayOf(), byteArrayOf(), byteArrayOf(42))
            NfcOutcome.Read(NfcTag(byteArrayOf(1), NfcWire.NDEF_TECHNOLOGY, listOf(record)))
        }
        return sent.single()
    }

    @Test fun t2072PausedActivityCannotPublishAnUnfinishedTag() {
        val outcome = readAtCutoff(owner::detach)
        assertEquals(NfcStatus.CANCELLED, outcome.status)
        assertTrue(outcome is NfcOutcome.Refused)
    }

    @Test fun t2072ClearedAuthorizationCannotPublishAnUnfinishedTag() {
        val outcome = readAtCutoff(owner::revoke)
        assertEquals(NfcStatus.UNAUTHORIZED, outcome.status)
        assertTrue(outcome is NfcOutcome.Refused)
    }

    @Test fun t2072CancellationPreservesAnEarlierAuthorizationRefusal() {
        val outcome = readAtCutoff { owner.revoke(); owner.cancel(); owner.detach() }
        assertEquals(NfcStatus.UNAUTHORIZED, outcome.status)
        assertTrue(outcome is NfcOutcome.Refused)
    }
}
