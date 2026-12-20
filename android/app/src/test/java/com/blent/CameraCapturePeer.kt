package com.blent

import java.io.DataInputStream
import java.net.ServerSocket
import java.net.Socket
import java.net.SocketException

/** The test owns the listener until its capture attempt returns, including pre-connect failures. */
internal object CameraCapturePeer {
    fun read(server: ServerSocket, failFeedback: Boolean): List<ByteArray> {
        val packets = mutableListOf<ByteArray>()
        repeat(if (failFeedback) 2 else 1) { connection ->
            val peer = try { server.accept() } catch (error: SocketException) {
                if (server.isClosed) return packets
                throw error
            }
            peer.use { exchange(it, packets, failFeedback && connection == 0) }
        }
        return packets
    }

    private fun exchange(peer: Socket, packets: MutableList<ByteArray>, dropFeedback: Boolean) {
        CameraEncoderShadow.step = 0
        val input = DataInputStream(peer.getInputStream())
        val output = peer.getOutputStream().buffered()
        input.readFully(ByteArray(102))
        val name = ByteArray(input.readUnsignedByte().also { require(it in 1..128) })
        input.readFully(name)
        require(name.all { it.toInt() in 33..126 })
        require(input.readUnsignedShort() in 256..20000)
        require(input.readUnsignedByte() == 30)
        output.write("OK".toByteArray())
        output.flush()
        var sequence = 0L
        while (true) {
            // EOF at the next packet boundary is normal after scoped capture closure.
            if (input.read() < 0) return
            input.readFully(ByteArray(9))
            val size = input.readInt()
            require(size in 1..CameraWire.MAX_PACKET)
            packets.add(ByteArray(size).also(input::readFully))
            if (dropFeedback) return
            CameraTuningFixture.reply(output, ++sequence)
            output.flush()
        }
    }
}
