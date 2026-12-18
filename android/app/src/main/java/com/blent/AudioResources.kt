package com.blent

import java.net.Socket
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicReference

internal class AudioResources {
    private val stopped = AtomicBoolean(false)
    private val socket = AtomicReference<Socket?>(null)
    fun attach(value: Socket?) {
        socket.set(value)
        if (stopped.get()) runCatching { socket.getAndSet(null)?.close() }
    }
    val hasAttachedSocket get() = socket.get() != null

    /** The worker borrows sole close ownership across native start.
     * Stop during an admitted start returns immediately; finally settles the socket. */
    fun startMicrophone(transport: Socket, start: () -> Unit): Boolean {
        if (!socket.compareAndSet(transport, null)) return false
        try {
            if (stopped.get() || transport.isClosed) return false
            start()
        } finally { attach(transport) }
        return !stopped.get()
    }
    fun cancel() { stopped.set(true); runCatching { socket.getAndSet(null)?.close() } }
}
