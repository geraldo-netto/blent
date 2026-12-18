package com.blent.connection

import java.lang.ref.WeakReference

/** Returns only to the same serialized producer. Queued frames do not keep
 * a retired producer or its idle scratch alive. */
internal class ConnectionProducerReturn(owner: ConnectionProducerScratch) {
    private val producer = WeakReference(owner)

    fun complete(bytes: ByteArray) {
        producer.get()?.recycle(bytes)
    }
}

/** At most one idle full block. Its separate grant is bounded by the local
 * block size even while another array is owned by a native read or the mux. */
internal class ConnectionProducerScratch {
    val receipt = ConnectionProducerReturn(this)
    private var idle: ByteArray? = null
    private var stopped = false

    fun take(): ByteArray? {
        val bytes = idle
        idle = null
        return bytes
    }

    fun recycle(bytes: ByteArray) {
        if (!stopped && idle == null) idle = bytes
    }

    fun stop() {
        stopped = true
        idle = null
    }
}
