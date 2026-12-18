package com.blent

import org.json.JSONObject

internal fun renderAckText(sequence: Int, decodeMicros: Int, decoder: String?): String =
    buildString(64) {
        append("{\"type\":\"rendered\"")
        if (decoder != null) {
            append(",\"decoder\":")
            append(JSONObject.quote(decoder))
        }
        append(",\"seq\":")
        append(sequence.toLong() and 0xFFFF_FFFFL)
        if (decodeMicros >= 0) {
            append(",\"decode_us\":")
            append(decodeMicros)
        }
        append('}')
    }
