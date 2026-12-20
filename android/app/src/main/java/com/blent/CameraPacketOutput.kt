package com.blent

import java.io.IOException
import java.net.SocketTimeoutException
import java.nio.ByteBuffer
import java.nio.channels.SocketChannel
import okio.AsyncTimeout
import okio.BufferedSink

/** Complete camera records borrow their source only until this send returns. */
internal class CameraPacketOutput(private val sink: BufferedSink, channel: SocketChannel? = null) {
    private val gathered = channel?.let(::GatheredCameraPackets)

    fun send(revision: Long, status: Int, starts: Int, marker: ByteArray, source: ByteBuffer, offset: Int, size: Int, deadline: Long) {
        val payload = CameraWire.packetView(source, offset, size)
        val prefix = if (marker.size <= CameraWire.MAX_PACKET - size) marker else byteArrayOf()
        val direct = gathered
        if (direct != null && source.isDirect) {
            direct.send(revision, status, starts, prefix, payload, deadline)
            return
        }
        val timeout = sink.timeout().deadlineNanoTime(deadline)
        try {
            sink.writeLong(revision).writeByte(status).writeByte(starts)
            CameraWire.writePacket(sink, payload, prefix)
        } finally { timeout.clearDeadline() }
    }
}

private class GatheredCameraPackets(private val channel: SocketChannel) {
    private val header = ByteBuffer.allocateDirect(14 + 73)
    private val timeout = object : AsyncTimeout() {
        override fun timedOut() { runCatching { channel.close() } }
    }

    fun send(revision: Long, status: Int, starts: Int, prefix: ByteArray, payload: ByteBuffer, deadline: Long) {
        header.clear()
        header.putLong(revision).put(status.toByte()).put(starts.toByte()).putInt(payload.remaining() + prefix.size).put(prefix)
        header.flip()
        val spans = arrayOf(header, payload)
        timeout.deadlineNanoTime(deadline)
        try { timeout.withTimeout { drain(spans, payload, deadline) } }
        finally { timeout.clearDeadline() }
    }

    private fun drain(spans: Array<ByteBuffer>, payload: ByteBuffer, deadline: Long) {
        while (header.hasRemaining() || payload.hasRemaining()) {
            if (System.nanoTime() >= deadline) throw SocketTimeoutException("Camera write exceeded freshness budget")
            if (channel.write(spans) == 0L) throw IOException("Camera write made no progress")
        }
    }
}
