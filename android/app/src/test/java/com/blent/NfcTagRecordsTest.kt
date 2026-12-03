package com.blent

import android.content.Intent
import android.nfc.FormatException
import android.nfc.NdefRecord
import android.nfc.TagLostException
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import java.io.IOException
import java.net.ServerSocket
import kotlin.concurrent.thread

/** T1667: tag boundaries, failure mapping, invitation parsing and acknowledged delivery. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [27, 34])
class NfcTagRecordsTest {
    private val tech = arrayOf("android.nfc.tech.NfcA", "android.nfc.tech.Ndef")
    private fun record(payload: Int) = NdefRecord(NdefRecord.TNF_EXTERNAL_TYPE, "a:b".toByteArray(), ByteArray(0), ByteArray(payload))

    @Test fun t1667RecordAndByteBoundariesRejectOnePastEachLimit() {
        val empty = NdefRecord(NdefRecord.TNF_EMPTY, null, null, null)
        assertTrue(NfcTagRecords.outcome(ByteArray(7), tech, Array(NfcWire.MAX_RECORDS) { empty }) is NfcOutcome.Read)
        assertEquals(NfcStatus.TOO_LARGE, NfcTagRecords.outcome(ByteArray(7), tech, Array(NfcWire.MAX_RECORDS + 1) { empty }).status)
        val atLimit = NfcTagRecords.outcome(ByteArray(7), tech, arrayOf(record(NfcWire.MAX_NDEF_BYTES - 3)))
        assertEquals(NfcWire.MAX_NDEF_BYTES - 3, (atLimit as NfcOutcome.Read).tag.records.single().payload.size)
        assertEquals(1 or NfcWire.NDEF_TECHNOLOGY, atLimit.tag.technologies)
        assertEquals(NfcStatus.TOO_LARGE, NfcTagRecords.outcome(ByteArray(7), tech, arrayOf(record(NfcWire.MAX_NDEF_BYTES - 2))).status)
        assertEquals(NfcStatus.EMPTY, NfcTagRecords.outcome(ByteArray(7), tech, null).status)
        assertEquals(NfcStatus.EMPTY, NfcTagRecords.outcome(ByteArray(7), tech, arrayOf()).status)
        assertEquals(NfcStatus.MALFORMED, NfcTagRecords.outcome(ByteArray(NfcWire.MAX_TAG_ID + 1), tech, arrayOf(empty)).status)
    }

    @Test fun t1667ReaderFailuresMapToExplicitStatuses() {
        assertEquals(NfcStatus.MALFORMED, NfcTagRecords.failure(FormatException("bad")))
        for (lost in listOf(TagLostException(), IOException("closed"), SecurityException("stale tag"))) {
            assertEquals(NfcStatus.TAG_LOST, NfcTagRecords.failure(lost))
        }
        assertEquals(NfcStatus.MALFORMED, NfcTagRecords.failure(IllegalStateException()))
    }

    @Test fun t1667InvitationRequiresBoundedCredentialPortAndWait() {
        fun intent(token: String = "ab".repeat(32), port: Int = 4000, wait: Int = 30) =
            Intent().putExtra("token", token).putExtra("port", port).putExtra("wait_seconds", wait)
        assertNotNull(NfcEndpointIntent.read(intent()))
        for (port in listOf(-1, 0, 1, 65535, 65536)) assertEquals(port in 1..65535, NfcEndpointIntent.read(intent(port = port)) != null)
        for (wait in listOf(0, 4, 5, 120, 121)) assertEquals(wait in 5..120, NfcEndpointIntent.read(intent(wait = wait)) != null)
        for (token in listOf("", "AB".repeat(32), "ab".repeat(33), "\$(touch x)")) assertNull(NfcEndpointIntent.read(intent(token)))
        assertNull(NfcEndpointIntent.read(Intent()))
        assertFalse(NfcEndpointIntent.read(intent()).toString().contains("ab".repeat(32)))
        val app = org.robolectric.RuntimeEnvironment.getApplication()
        val component = android.content.ComponentName(app, NfcReceiver::class.java)
        assertEquals("android.permission.DUMP", app.packageManager.getReceiverInfo(component, 0).permission)
        val codes = mutableListOf<Int>()
        val observer = object : android.content.BroadcastReceiver() {
            override fun onReceive(context: android.content.Context, intent: Intent) { codes += resultCode }
        }
        for (sent in listOf(intent(token = "cd".repeat(32)), intent(port = 0))) {
            NfcInvitations.request.value = null
            app.sendOrderedBroadcast(sent.setComponent(component), null, observer, null, 0, null, null)
            org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle()
        }
        assertEquals("T1667 acknowledged only the valid invitation", listOf(1, 0), codes)
        assertNull(NfcInvitations.request.value)
    }

    @Test fun t1667SenderRequiresTheHostAcknowledgement() {
        for (reply in listOf(NfcWire.ACK, 0, -1)) {
            ServerSocket(0).use { server ->
                val received = ByteArray(77)
                val host = thread {
                    server.accept().use { socket ->
                        var offset = 0
                        while (offset < received.size) offset += socket.getInputStream().read(received, offset, received.size - offset)
                        if (reply >= 0) socket.getOutputStream().write(reply)
                    }
                }
                val endpoint = NfcEndpoint("ab".repeat(32), server.localPort, 30)
                val delivered = NfcSocketSender.send(endpoint, NfcOutcome.Refused(NfcStatus.DISABLED))
                host.join()
                assertEquals(reply == NfcWire.ACK, delivered)
                assertEquals("BLNFC001" + "ab".repeat(32), String(received, 0, 72, Charsets.US_ASCII))
                assertArrayEquals(byteArrayOf(2, 0, 0, 0, 0), received.copyOfRange(72, 77))
            }
        }
        val closed = ServerSocket(0).use { it.localPort }
        assertFalse(NfcSocketSender.send(NfcEndpoint("ab".repeat(32), closed, 30), NfcOutcome.Refused(NfcStatus.DISABLED)))
    }
}
