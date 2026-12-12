package com.blent.benchmark

import java.io.DataInputStream

/** Owned by one replay worker. A synchronous consumer borrows until return.
 * DecoderInputConsumer detaches bytes before an asynchronous offer returns. */
internal class UsbPayload {
    private var bytes = ByteArray(0)

    fun read(input: DataInputStream, size: Int): ByteArray {
        require(size in 1..(8 * 1024 * 1024))
        if (size > bytes.size) {
            bytes = ByteArray(maxOf(size, minOf(8 * 1024 * 1024, bytes.size * 2)))
        }
        input.readFully(bytes, 0, size)
        return bytes
    }
}
