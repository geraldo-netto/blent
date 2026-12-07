package com.blent

import android.app.Activity
import android.nfc.FormatException
import android.nfc.NdefRecord
import android.nfc.NfcAdapter
import android.nfc.Tag
import android.nfc.TagLostException
import android.nfc.tech.Ndef
import android.os.Handler
import android.os.Looper
import java.io.IOException
import java.net.InetSocketAddress
import java.net.Socket

/** T1667: reader-mode registration for one resumed Activity. */
internal class AndroidNfcReader(private val activity: Activity) : NfcReaderPort {
    private val adapter: NfcAdapter? = NfcAdapter.getDefaultAdapter(activity)
    override fun availability(): NfcAvailability = when {
        adapter == null -> NfcAvailability.UNSUPPORTED
        !adapter.isEnabled -> NfcAvailability.DISABLED
        else -> NfcAvailability.ENABLED
    }
    override fun enable(onTag: (NfcTagSource) -> Unit) {
        val flags = NfcAdapter.FLAG_READER_NFC_A or NfcAdapter.FLAG_READER_NFC_B or NfcAdapter.FLAG_READER_NFC_F or
            NfcAdapter.FLAG_READER_NFC_V or NfcAdapter.FLAG_READER_NFC_BARCODE
        checkNotNull(adapter).enableReaderMode(activity, { tag -> onTag(AndroidNfcTag(tag)) }, flags, null)
    }
    override fun disable() { adapter?.disableReaderMode(activity) }
}

/** Reads the tag's NDEF message within a two-second deadline. The watchdog
 * ([run]) closes the connection from the main thread to cancel a blocked read. */
internal class AndroidNfcTag(private val tag: Tag) : NfcTagSource, Runnable {
    private val ndef: Ndef? = Ndef.get(tag)
    override fun read(): NfcOutcome {
        val ndef = ndef ?: return NfcOutcome.Refused(NfcStatus.NOT_NDEF)
        val watchdog = Handler(Looper.getMainLooper())
        watchdog.postDelayed(this, READ_DEADLINE_MS)
        return try {
            ndef.connect()
            NfcTagRecords.outcome(tag.id ?: ByteArray(0), tag.techList, ndef.ndefMessage?.records)
        } catch (error: Exception) {
            NfcOutcome.Refused(NfcTagRecords.failure(error))
        } finally {
            watchdog.removeCallbacks(this)
            run()
        }
    }
    override fun run() { runCatching { ndef?.close() } }
    private companion object { const val READ_DEADLINE_MS = 2_000L }
}

internal object NfcTagRecords {
    /** Applies the shared bounds before anything leaves the tablet. */
    fun outcome(id: ByteArray, techList: Array<String>, records: Array<NdefRecord>?): NfcOutcome {
        if (records == null || records.isEmpty()) return NfcOutcome.Refused(NfcStatus.EMPTY)
        if (records.size > NfcWire.MAX_RECORDS || records.sumOf { it.type.size + it.id.size + it.payload.size } > NfcWire.MAX_NDEF_BYTES) {
            return NfcOutcome.Refused(NfcStatus.TOO_LARGE)
        }
        return try {
            val converted = records.map { NfcRecord(it.tnf.toInt(), it.type, it.id, it.payload) }
            NfcOutcome.Read(NfcTag(id, NfcWire.technologies(techList) or NfcWire.NDEF_TECHNOLOGY, converted))
        } catch (_: IllegalArgumentException) {
            NfcOutcome.Refused(NfcStatus.MALFORMED)
        }
    }

    fun failure(error: Exception): NfcStatus = when (error) {
        is FormatException -> NfcStatus.MALFORMED
        is TagLostException, is IOException, is SecurityException -> NfcStatus.TAG_LOST
        else -> NfcStatus.MALFORMED
    }
}

/** Sends one greeting and outcome to the invited loopback port and requires the
 * host acknowledgement. The credential never appears in logs or exceptions. */
internal object NfcSocketSender : NfcSender {
    override fun send(endpoint: NfcEndpoint, outcome: NfcOutcome): Boolean {
        val socket = Socket()
        if (!endpoint.lifetime.own(socket)) { socket.close(); return false }
        var delivered = false
        try {
            delivered = exchange(socket, endpoint, outcome)
            return delivered
        } catch (_: IOException) { return false }
        finally {
            if (!endpoint.usb || !delivered) endpoint.lifetime.release(socket)
        }
    }
    private fun exchange(socket: Socket, endpoint: NfcEndpoint, outcome: NfcOutcome): Boolean {
        socket.connect(InetSocketAddress("127.0.0.1", endpoint.port), 2_000)
        socket.soTimeout = 5_000
        val output = socket.getOutputStream()
        output.write(NfcWire.greeting(endpoint.token) + NfcWire.encode(outcome))
        output.flush()
        if (socket.getInputStream().read() != NfcWire.ACK) return false
        if (endpoint.usb) {
            output.write(NfcWire.ACK)
            output.flush()
        }
        return true
    }
}
