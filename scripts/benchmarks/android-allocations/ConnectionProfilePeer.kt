package com.blent

import android.os.SystemClock
import com.blent.connection.ConnectionFlow
import com.blent.connection.ConnectionManagement
import com.blent.connection.ConnectionWire
import java.io.DataInputStream
import java.net.Socket

internal data class ConnectionPeerSample(
    val readyAtNs: Long, val finishedAtNs: Long, val exchanges: Int,
    val sentFrames: Int, val receivedFrames: Int,
)

/** One bounded synthetic peer. Only the management channel is funded. The test
 * checks application replies and leaves media channels and permissions untouched. */
internal class ConnectionProfilePeer(socket: Socket) {
    private val reader = DataInputStream(socket.getInputStream())
    private val writer = socket.getOutputStream()
    private val headerBytes = ByteArray(ConnectionWire.HEADER_BYTES)
    private val flow = ConnectionFlow(1, 1, ConnectionWire.MANAGEMENT, CONNECTION_PROFILE_CAPACITY)
    private val credential = ConnectionManagement.Credential(ByteArray(32))
    private var sent = 0
    private var received = 0

    fun exchange(): ConnectionPeerSample {
        send(ConnectionWire.CREDIT, ByteArray(0), CONNECTION_PROFILE_CAPACITY)
        expect(ConnectionManagement.Capabilities(0))
        val ready = SystemClock.elapsedRealtimeNanos()
        repeat(CONNECTION_PROFILE_EXCHANGES) { index -> exchange(index + 1L) }
        return ConnectionPeerSample(ready, SystemClock.elapsedRealtimeNanos(), CONNECTION_PROFILE_EXCHANGES, sent, received)
    }

    private fun exchange(request: Long) {
        val key = ConnectionManagement.Key(ConnectionManagement.Resource.DISPLAY, request, 1)
        sendMessage(ConnectionManagement.Offer(key, credential, ConnectionManagement.Display))
        expect(ConnectionManagement.ResultMessage(key, ConnectionManagement.Outcome.UNAVAILABLE))
        sendMessage(ConnectionManagement.Revoke(key, ConnectionManagement.Reason.REQUESTED))
        expect(ConnectionManagement.ResultMessage(key, ConnectionManagement.Outcome.REVOKED))
    }

    private fun sendMessage(message: ConnectionManagement.Message) {
        send(ConnectionWire.DATA, ConnectionManagement.encode(message), 0)
    }

    private fun send(kind: Int, payload: ByteArray, credit: Int) {
        ConnectionWire.encode(flow.send(kind, payload.size, credit), headerBytes)
        writer.write(headerBytes)
        writer.write(payload)
        writer.flush()
        sent++
    }

    private fun expect(expected: ConnectionManagement.Message) {
        repeat(8) {
            reader.readFully(headerBytes)
            val header = ConnectionWire.decode(headerBytes)
            check(header.kind == ConnectionWire.CREDIT || header.kind == ConnectionWire.DATA)
            received++
            flow.receive(header)
            if (header.kind == ConnectionWire.DATA) {
                check(header.length in ConnectionManagement.HEADER_BYTES..ConnectionManagement.MAX_RECORD_BYTES)
                val bytes = ByteArray(header.length)
                reader.readFully(bytes)
                check(ConnectionManagement.decode(bytes) == expected)
                flow.release(bytes.size)
                return
            }
        }
        error("Connection peer received credit without its expected management reply")
    }
}
