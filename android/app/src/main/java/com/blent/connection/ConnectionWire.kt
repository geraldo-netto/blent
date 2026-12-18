package com.blent.connection

/** T846 portable envelope. Parsing grants no peer identity or media consent. */
internal object ConnectionWire {
    const val HEADER_BYTES = 40
    const val CHANNELS = 7
    const val MAX_PAYLOAD = 65536
    const val MAX_CREDIT = 1048576
    const val DATA = 0
    const val CREDIT = 1
    const val CLOSE = 2
    const val RESET = 3
    const val CONTROL = 1
    const val DISPLAY = 2
    const val CAMERA = 3
    const val MICROPHONE = 4
    const val SPEAKER = 5
    const val MANAGEMENT = 6
    const val NFC = 7

    data class Header(
        val kind: Int, val channel: Int, val session: Long, val generation: Long,
        val sequence: Long, val length: Int, val credit: Int,
    )

    fun validate(header: Header) {
        require(header.kind in DATA..RESET && header.channel in 1..CHANNELS)
        require(header.session > 0 && header.generation > 0 && header.sequence >= 0)
        validateBody(header)
    }

    private fun validateBody(header: Header) {
        when (header.kind) {
            DATA -> require(header.length in 1..MAX_PAYLOAD && header.credit == 0)
            CREDIT -> require(header.length == 0 && header.credit in 1..MAX_CREDIT)
            else -> require(header.length == 0 && header.credit == 0)
        }
    }

    /** Validate before changing the output; callers can reuse the fixed header. */
    fun encode(header: Header, output: ByteArray) {
        require(output.size == HEADER_BYTES)
        validate(header)
        putInt(output, 0, 0x424c4e54)
        output[4] = 1
        output[5] = header.kind.toByte()
        output[6] = header.channel.toByte()
        output[7] = 0
        putLong(output, 8, header.session)
        putLong(output, 16, header.generation)
        putLong(output, 24, header.sequence)
        putInt(output, 32, header.length)
        putInt(output, 36, header.credit)
    }

    fun decode(input: ByteArray): Header {
        require(input.size == HEADER_BYTES)
        require(intAt(input, 0) == 0x424c4e54 && input[4].toInt() == 1 && input[7].toInt() == 0)
        return Header(
            input[5].toInt(), input[6].toInt(),
            longAt(input, 8), longAt(input, 16), longAt(input, 24),
            intAt(input, 32), intAt(input, 36),
        ).also(::validate)
    }

    private fun putInt(output: ByteArray, offset: Int, value: Int) {
        output[offset] = (value ushr 24).toByte()
        output[offset + 1] = (value ushr 16).toByte()
        output[offset + 2] = (value ushr 8).toByte()
        output[offset + 3] = value.toByte()
    }

    private fun putLong(output: ByteArray, offset: Int, value: Long) {
        putInt(output, offset, (value ushr 32).toInt())
        putInt(output, offset + 4, value.toInt())
    }

    private fun intAt(input: ByteArray, offset: Int): Int =
        (input[offset].toInt() shl 24) or
            ((input[offset + 1].toInt() and 0xff) shl 16) or
            ((input[offset + 2].toInt() and 0xff) shl 8) or
            (input[offset + 3].toInt() and 0xff)

    private fun longAt(input: ByteArray, offset: Int): Long =
        (intAt(input, offset).toLong() shl 32) or
            (intAt(input, offset + 4).toLong() and 0xffff_ffffL)
}
