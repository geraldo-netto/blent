package com.blent.connection

/** Portable runtime contracts. Implementations own protocol policy; native
 * adapters own threads, sockets, permissions and actual retirement evidence.
 * Frame/consumer buffers stay inside the connection process, never on Binder. */
internal data class ConnectionSessionLimits(
    val capacity: Int = 262144, val messages: Int = 64,
    val quantum: Int = 65536, val resourceTimeoutMs: Long = 120000,
) {
    init {
        ConnectionWindow.validate(capacity)
        require(messages in 1..1024 && quantum in 1..ConnectionWire.MAX_PAYLOAD)
        require(resourceTimeoutMs in 1..600000)
    }
}

internal enum class ConnectionResourceState { ADMITTED, CLOSING, RETIRED }
internal sealed interface ConnectionSessionEvent {
    data class Offered(val lease: ConnectionResourceLease, val credential: ConnectionManagement.Credential,
        val profile: ConnectionManagement.Profile) : ConnectionSessionEvent
    data class State(val lease: ConnectionResourceLease, val state: ConnectionResourceState) : ConnectionSessionEvent
    data class Readable(val lease: ConnectionResourceLease, val channel: Int) : ConnectionSessionEvent
}

/** One bounded destination, valid only for its original input and owner.
 * The reader returns each loan before borrowing the next contiguous span. */
internal class ConnectionIncoming(
    val header: ConnectionWire.Header, private val bytes: ByteArray, private val tail: Int,
) {
    fun window(offset: Int): ConnectionBuffer {
        require(offset in 0 until header.length)
        val start = (tail + offset) % bytes.size
        return ConnectionBuffer(bytes, start, minOf(header.length - offset, bytes.size - start))
    }
}

internal interface ConnectionMediaInput {
    fun reserve(header: ConnectionWire.Header): ConnectionIncoming?
    fun receive(input: ConnectionIncoming, now: Long)
}

internal interface ConnectionSession : ConnectionEndpoints, ConnectionMediaInput {
    /** Consume a complete validated frame synchronously; no input loan retained. */
    fun receive(frame: ConnectionFrame, now: Long)
    fun nextFrame(now: Long): ConnectionFrame?
    fun written(frame: ConnectionFrame, now: Long)
    fun tick(now: Long)
    fun disconnect()
    fun transportRetired()
}
