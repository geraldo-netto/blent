package com.blent

import java.io.ByteArrayOutputStream

/** T1666: wire codes shared with common/src/nfc.rs. */
internal enum class NfcStatus(val code: Int) {
    READ(0), UNSUPPORTED(1), DISABLED(2), UNAUTHORIZED(3), TIMED_OUT(4), TAG_LOST(5),
    NOT_NDEF(6), EMPTY(7), MALFORMED(8), TOO_LARGE(9), CANCELLED(10),
}

/** One normalized NDEF record. Construction applies the NFC Forum type-name
 * rules and bounds; record contents are never interpreted on the tablet. */
internal class NfcRecord(val tnf: Int, type: ByteArray, id: ByteArray, payload: ByteArray) {
    val type: ByteArray = type.copyOf()
    val id: ByteArray = id.copyOf()
    val payload: ByteArray = payload.copyOf()
    init {
        require(tnf in 0..5) { "Unsupported NDEF type name format" }
        require(type.size <= 255 && id.size <= 255 && payload.size <= NfcWire.MAX_NDEF_BYTES)
        when (tnf) {
            0 -> require(type.isEmpty() && id.isEmpty() && payload.isEmpty())
            5 -> require(type.isEmpty())
            else -> require(type.isNotEmpty())
        }
    }
    val ndefBytes: Int get() = type.size + id.size + payload.size
}

internal class NfcTag(id: ByteArray, val technologies: Int, records: List<NfcRecord>) {
    val id: ByteArray = id.copyOf()
    val records: List<NfcRecord> = records.toList()
    init {
        require(id.size <= NfcWire.MAX_TAG_ID)
        require(technologies and NfcWire.KNOWN_TECHNOLOGIES.inv() == 0)
        require(technologies and NfcWire.NDEF_TECHNOLOGY != 0)
        require(records.size in 1..NfcWire.MAX_RECORDS)
        require(records.sumOf { it.ndefBytes } <= NfcWire.MAX_NDEF_BYTES)
    }
}

/** Only [Read] carries tag data; unsupported, disabled and unauthorized readers
 * can report only an explicit empty refusal. */
internal sealed class NfcOutcome {
    abstract val status: NfcStatus
    class Read(val tag: NfcTag) : NfcOutcome() { override val status = NfcStatus.READ }
    class Refused(override val status: NfcStatus) : NfcOutcome() {
        init { require(status != NfcStatus.READ) }
    }
}

internal object NfcWire {
    const val MAX_TAG_ID = 16
    const val MAX_RECORDS = 64
    const val MAX_NDEF_BYTES = 65_536
    const val ACK = 1
    const val MIN_WAIT_SECONDS = 5
    const val MAX_WAIT_SECONDS = 120
    const val LAUNCH_MARGIN_SECONDS = 30
    /** Android technology class names in the independent contract bit order. */
    val TECHNOLOGIES = listOf("NfcA", "NfcB", "NfcF", "NfcV", "IsoDep", "MifareClassic",
        "MifareUltralight", "Ndef", "NdefFormatable", "NfcBarcode")
    const val NDEF_TECHNOLOGY = 1 shl 7
    val KNOWN_TECHNOLOGIES = (1 shl TECHNOLOGIES.size) - 1
    private val TOKEN = Regex("[0-9a-f]{64}")

    /** Unknown future framework classes are omitted, never guessed. */
    fun technologies(techList: Array<String>): Int = techList.fold(0) { bits, name ->
        val index = TECHNOLOGIES.indexOf(name.substringAfterLast('.'))
        if (index < 0) bits else bits or (1 shl index)
    }

    fun greeting(token: String): ByteArray {
        require(TOKEN.matches(token)) { "Invalid NFC credential" }
        return "BLNFC001".toByteArray(Charsets.US_ASCII) + token.toByteArray(Charsets.US_ASCII)
    }

    fun encode(outcome: NfcOutcome): ByteArray {
        val body = if (outcome is NfcOutcome.Read) tagBody(outcome.tag) else ByteArray(0)
        val frame = ByteArrayOutputStream(5 + body.size)
        frame.write(outcome.status.code)
        writeInt(frame, body.size)
        frame.write(body)
        return frame.toByteArray()
    }

    private fun tagBody(tag: NfcTag): ByteArray {
        val body = ByteArrayOutputStream()
        body.write(tag.id.size)
        body.write(tag.id)
        body.write(tag.technologies shr 8)
        body.write(tag.technologies)
        body.write(tag.records.size)
        for (record in tag.records) {
            body.write(record.tnf)
            body.write(record.type.size)
            body.write(record.id.size)
            writeInt(body, record.payload.size)
            body.write(record.type)
            body.write(record.id)
            body.write(record.payload)
        }
        return body.toByteArray()
    }

    private fun writeInt(output: ByteArrayOutputStream, value: Int) {
        for (shift in intArrayOf(24, 16, 8, 0)) output.write(value ushr shift)
    }
}
