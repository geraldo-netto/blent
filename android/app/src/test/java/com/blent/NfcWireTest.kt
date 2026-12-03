package com.blent

import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

/** T1666: the tablet producer agrees with the shared NFC contract vectors. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class NfcWireTest {
    private val names = listOf("nfc_a", "nfc_b", "nfc_f", "nfc_v", "iso_dep", "mifare_classic",
        "mifare_ultralight", "ndef", "ndef_formatable", "nfc_barcode")
    private val vectors = checkNotNull(javaClass.getResourceAsStream("/nfc-v1.json"))
        .bufferedReader().use { JSONObject(it.readText()) }

    private fun hex(text: String) = ByteArray(text.length / 2) { text.substring(it * 2, it * 2 + 2).toInt(16).toByte() }
    private fun hex(bytes: ByteArray) = bytes.joinToString("") { "%02x".format(it) }
    private fun status(name: String) = NfcStatus.values().single { it.name.lowercase() == name }

    private fun record(value: JSONObject) = NfcRecord(value.getInt("tnf"), hex(value.getString("type")),
        hex(value.getString("id")), hex(value.getString("payload")))

    private fun outcome(value: JSONObject): NfcOutcome {
        val status = status(value.getString("status"))
        if (status != NfcStatus.READ) return NfcOutcome.Refused(status)
        val tag = value.getJSONObject("tag")
        val technologies = tag.getJSONArray("technologies").let { list ->
            (0 until list.length()).fold(0) { bits, index -> bits or (1 shl names.indexOf(list.getString(index))) }
        }
        val records = tag.getJSONArray("records").let { list -> (0 until list.length()).map { record(list.getJSONObject(it)) } }
        return NfcOutcome.Read(NfcTag(hex(tag.getString("id")), technologies, records))
    }

    private fun cases(name: String): List<JSONObject> = vectors.getJSONArray(name).let { list: JSONArray ->
        (0 until list.length()).map { list.getJSONObject(it) }
    }

    @Test fun t1666SharedVectorsMatchTabletEncoding() {
        val statuses = mutableSetOf<NfcStatus>()
        for (case in cases("valid")) {
            val outcome = outcome(case.getJSONObject("outcome"))
            statuses += outcome.status
            assertEquals(case.getString("name"), case.getString("hex"), hex(NfcWire.encode(outcome)))
        }
        assertEquals(NfcStatus.values().toSet(), statuses)
        val greeting = vectors.getJSONObject("greeting")
        assertEquals(greeting.getString("hex"), hex(NfcWire.greeting(greeting.getString("token"))))
        assertEquals(vectors.getString("ack").toInt(16), NfcWire.ACK)
        for ((index, status) in NfcStatus.values().withIndex()) assertEquals(index, status.code)
    }

    @Test fun t1666InvalidFieldsCannotConstructTabletOutcomes() {
        for (case in cases("invalid_fields")) {
            assertTrue(case.getString("name"), runCatching { outcome(case.getJSONObject("outcome")) }.isFailure)
        }
        assertTrue(runCatching { NfcOutcome.Refused(NfcStatus.READ) }.isFailure)
        for (token in listOf("", "short", "\$(touch ignored)", "AB".repeat(32), "é".repeat(32), "ab".repeat(33))) {
            assertTrue(token, runCatching { NfcWire.greeting(token) }.isFailure)
        }
    }

    @Test fun t1666UnavailableDisabledAndUnauthorizedEncodeNoTagData() {
        for (status in NfcStatus.values().filter { it != NfcStatus.READ }) {
            assertArrayEquals(byteArrayOf(status.code.toByte(), 0, 0, 0, 0), NfcWire.encode(NfcOutcome.Refused(status)))
        }
    }

    @Test fun t1666BoundsRejectOnePastEachLimit() {
        val empty = { NfcRecord(0, ByteArray(0), ByteArray(0), ByteArray(0)) }
        val ndef = NfcWire.NDEF_TECHNOLOGY
        for (length in 0..NfcWire.MAX_TAG_ID + 1) {
            assertEquals(length <= NfcWire.MAX_TAG_ID, runCatching { NfcTag(ByteArray(length), ndef, listOf(empty())) }.isSuccess)
        }
        for (count in listOf(0, 1, NfcWire.MAX_RECORDS, NfcWire.MAX_RECORDS + 1)) {
            assertEquals(count in 1..NfcWire.MAX_RECORDS, runCatching { NfcTag(ByteArray(0), ndef, List(count) { empty() }) }.isSuccess)
        }
        for (bit in 0 until 32) {
            assertEquals("bit $bit", bit < NfcWire.TECHNOLOGIES.size,
                runCatching { NfcTag(ByteArray(0), ndef or (1 shl bit), listOf(empty())) }.isSuccess)
        }
        val large = { size: Int -> NfcRecord(4, "a:b".toByteArray(), ByteArray(0), ByteArray(size)) }
        val atLimit = large(NfcWire.MAX_NDEF_BYTES - 3)
        val encoded = NfcWire.encode(NfcOutcome.Read(NfcTag(ByteArray(0), ndef, listOf(atLimit))))
        assertEquals(5 + 1 + 2 + 1 + 7 + NfcWire.MAX_NDEF_BYTES, encoded.size)
        assertTrue(runCatching { NfcTag(ByteArray(0), ndef, listOf(large(NfcWire.MAX_NDEF_BYTES - 2))) }.isFailure)
        assertTrue(runCatching { NfcTag(ByteArray(0), ndef, listOf(atLimit, large(1))) }.isFailure)
        assertTrue(runCatching { large(NfcWire.MAX_NDEF_BYTES + 1) }.isFailure)
        for (tnf in -1..8) assertEquals(tnf in 0..5, runCatching { NfcRecord(tnf, if (tnf in 1..4) byteArrayOf(1) else ByteArray(0), ByteArray(0), ByteArray(0)) }.isSuccess)
        for (length in listOf(255, 256)) {
            assertEquals(length == 255, runCatching { NfcRecord(2, ByteArray(length), byteArrayOf(1), ByteArray(0)) }.isSuccess)
            assertEquals(length == 255, runCatching { NfcRecord(2, byteArrayOf(1), ByteArray(length), ByteArray(0)) }.isSuccess)
        }
    }

    @Test fun t1666TechnologyListMapsOnlyKnownFrameworkClasses() {
        val list = arrayOf("android.nfc.tech.NfcA", "android.nfc.tech.Ndef", "android.nfc.tech.Future", "android.nfc.tech.NfcBarcode")
        assertEquals(1 or NfcWire.NDEF_TECHNOLOGY or (1 shl 9), NfcWire.technologies(list))
        assertEquals(0, NfcWire.technologies(arrayOf()))
        val input = byteArrayOf(0x54)
        val record = NfcRecord(1, input, ByteArray(0), byteArrayOf(1))
        input[0] = 0
        assertEquals(0x54.toByte(), record.type[0])
    }
}
