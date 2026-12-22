package com.blent

import java.io.IOException
import java.net.InetSocketAddress
import java.net.Socket
import java.nio.ByteBuffer
import java.nio.channels.SocketChannel
import java.util.concurrent.TimeUnit
import okio.BufferedSink
import okio.BufferedSource
import okio.buffer
import okio.source
import okio.sink

internal object CameraWire {
    const val MAX_PACKET = 2 * 1024 * 1024

    fun connect(endpoint: CameraEndpoint, lens: CameraLens, rotation: Int, resources: CameraResources, capabilities: CameraTuningCapabilities, geometry: CameraGeometry, encoder: String, initialKbps: Int): CameraLink {
        val channel = SocketChannel.open()
        val socket = channel.socket()
        resources.interrupt { channel.close() }
        open(socket, endpoint.port)
        try {
            val sink = request(socket, endpoint, lens, rotation, capabilities, geometry, encoder, initialKbps)
            val input = socket.source().buffer()
            acceptGreeting(input)
            return CameraLink(CameraPacketOutput(sink, channel), input, endpoint.freshnessMs) { channel.close() }
        } catch (error: IOException) {
            throw CameraTransportException("Camera service connection stalled or disconnected", error)
        }
    }

    private fun open(socket: Socket, port: Int) {
        try {
            socket.connect(InetSocketAddress("127.0.0.1", port), 3000)
        } catch (error: IOException) {
            throw CameraTransportException("Cannot reach the computer camera service. Enable camera sharing in Blent on your computer.", error)
        }
    }

    private fun request(socket: Socket, endpoint: CameraEndpoint, lens: CameraLens, rotation: Int,
                        capabilities: CameraTuningCapabilities, geometry: CameraGeometry, encoder: String, initialKbps: Int): BufferedSink {
        socket.tcpNoDelay = true
        socket.soTimeout = 3000
        socket.sendBufferSize = 128 * 1024
        val sink = socket.sink().apply { timeout().timeout(3, TimeUnit.SECONDS) }.buffer()
        greeting(sink, endpoint.token, lens, rotation, capabilities, geometry, encoder, initialKbps, endpoint.fps)
        return sink
    }

    private fun acceptGreeting(input: BufferedSource) {
        val accepted = input.request(1) && input.readByte() == 'O'.code.toByte() &&
            input.request(1) && input.readByte() == 'K'.code.toByte()
        check(accepted) { "Desktop rejected camera connection" }
    }

    fun greeting(sink: BufferedSink, token: String, lens: CameraLens, rotation: Int, capabilities: CameraTuningCapabilities, geometry: CameraGeometry, encoder: String, initialKbps: Int, fps: Int) {
        require(token.matches(Regex("[0-9a-f]{64}")))
        require(rotation in 0..3)
        require(geometry.capture.valid() && geometry.output.valid())
        require(geometry.capture.width * geometry.output.height == geometry.capture.height * geometry.output.width)
        require(encoder.length in 1..128 && encoder.all { it.code in 33..126 })
        require(initialKbps in 256..20000)
        require(fps in CameraRates.INVITED)
        sink.writeUtf8("BLCAM009").writeUtf8(token).writeByte(lens.wire).writeByte(rotation)
        capabilities.write(sink)
        sink.writeShort(geometry.capture.width).writeShort(geometry.capture.height)
        sink.writeShort(geometry.output.width).writeShort(geometry.output.height)
        sink.writeByte(encoder.length).writeUtf8(encoder).writeShort(initialKbps).writeByte(fps)
        sink.flush()
    }

    fun packetView(source: ByteBuffer, offset: Int, size: Int): ByteBuffer {
        require(size in 1..MAX_PACKET) { "Invalid camera packet size" }
        require(offset >= 0 && offset <= source.limit() - size) { "Invalid camera buffer bounds" }
        return source.duplicate().apply { position(offset); limit(offset + size) }
    }

    fun packet(sink: BufferedSink, source: ByteBuffer, offset: Int, size: Int) {
        writePacket(sink, packetView(source, offset, size), byteArrayOf())
    }

    fun writePacket(sink: BufferedSink, view: ByteBuffer, prefix: ByteArray) {
        sink.writeInt(view.remaining() + prefix.size).write(prefix)
        // Emit one Okio segment at a time. Copying the complete payload into
        // Buffer before emitting would still allocate up to MAX_PACKET bytes.
        val end = view.limit()
        while (view.position() < end) {
            view.limit(minOf(end, view.position() + 8192))
            sink.write(view)
        }
        sink.flush()
    }
}
