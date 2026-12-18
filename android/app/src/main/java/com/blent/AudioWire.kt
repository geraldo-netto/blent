package com.blent

import java.net.InetSocketAddress
import java.net.Socket
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import okio.buffer
import okio.source
import okio.sink
import java.nio.ByteBuffer
import java.nio.ByteOrder
import okio.BufferedSource
import okio.BufferedSink

/** Current PCM contract matches common/src/audio/wire.rs. Credentials are session-only. */
internal class AudioWire(private val endpoint: AudioEndpoint) {
    init { require(endpoint.valid()) }
    private var generation = 0L
    private var sequence = 0L
    private var lastTime = -1L
    private var receiver: AudioPackets? = null
    // Only the synchronous sending worker owns this bounded PCM scratch.
    private var sendPcm: ByteArray? = null
    fun request(sink: BufferedSink, capabilities: Int, aec: Boolean) {
        require(capabilities in 1..7)
        writeRequest(sink, capabilities, aec)
    }
    fun unavailable(sink: BufferedSink) = writeRequest(sink, 0, false)
    private fun writeRequest(sink: BufferedSink, capabilities: Int, aec: Boolean) {
        sink.writeUtf8("BLAUREQ2").writeUtf8(endpoint.token).writeByte(capabilities)
            .writeByte(if (aec) 1 else 0).writeByte(endpoint.direction).writeByte(endpoint.processing).flush()
    }
    fun negotiate(source: BufferedSource) {
        // T724: one native-readiness budget covers the nonce and complete grant.
        source.timeout().timeout(5, java.util.concurrent.TimeUnit.SECONDS)
            .deadline(5, java.util.concurrent.TimeUnit.SECONDS)
        try { readGrant(source) } finally { source.timeout().clearDeadline() }
    }
    private fun readGrant(source: BufferedSource) {
        require(java.security.MessageDigest.isEqual(source.readByteArray(64), endpoint.token.toByteArray(Charsets.US_ASCII))) { "Audio host authentication failed" }
        val bytes = source.readByteArray(92)
        val protocol = String(bytes, 0, 8, Charsets.US_ASCII)
        require(protocol == "BLAUD002")
        require(String(bytes, 8, 64, Charsets.US_ASCII).matches(Regex("[0-9a-f]{64}")))
        val fields = ByteBuffer.wrap(bytes).order(ByteOrder.BIG_ENDIAN); fields.position(72)
        generation = fields.long
        require(generation != 0L)
        require(fields.get().toInt() == endpoint.direction && fields.get().toInt() == endpoint.direction)
        require(fields.int == 48000 && fields.short.toInt() == 480)
        require(fields.get().toInt() == endpoint.processing && fields.get().toInt() == if (endpoint.background) 1 else 0)
        require(fields.short.toInt() == endpoint.bufferMs)
        receiver = AudioPackets(generation, endpoint.direction)
    }
    fun receive(source: BufferedSource, admit: () -> Boolean): AudioBlock? =
        checkNotNull(receiver) { "Audio grant missing." }.read(source, admit)
    fun send(sink: BufferedSink, pcm: ShortArray, timestampUs: Long, gain: Int, clock: AudioClockSample? = null) {
        require(generation != 0L && sequence < Long.MAX_VALUE)
        require(pcm.size == 480 * endpoint.direction && gain in 0..200)
        require(timestampUs > lastTime)
        require(clock?.valid() != false)
        sink.writeLong(generation).writeLong(sequence).writeLong(timestampUs)
            .writeShort(pcm.size * 2 + 24).writeByte(endpoint.direction).writeByte(0)
        sink.writeLong(clock?.epoch ?: 0).writeLong(clock?.frames ?: 0).writeLong(clock?.nanos ?: 0)
        writePcm(sink, pcm, gain)
        sink.flush(); sequence++; lastTime = timestampUs
    }

    private fun writePcm(sink: BufferedSink, pcm: ShortArray, gain: Int) {
        val bytes = sendPcm ?: ByteArray(pcm.size * 2).also { sendPcm = it }
        var offset = 0
        for (sample in pcm) {
            val scaled = (sample.toInt() * gain / 100).coerceIn(-32768, 32767)
            bytes[offset] = scaled.toByte()
            bytes[offset + 1] = (scaled shr 8).toByte()
            offset += 2
        }
        sink.write(bytes)
    }
}

/** Socket and buffers borrowed only while the negotiated IO worker owns the session. */
internal class AudioSession(val socket: Socket, val wire: AudioWire,
    val source: BufferedSource, val sink: BufferedSink)

internal suspend fun <D : AutoCloseable> withAudioSession(endpoint: AudioEndpoint, socket: Socket,
    connected: (Socket?) -> Unit, open: () -> D, request: AudioSession.(D) -> Unit,
    negotiate: (AudioWire, BufferedSource) -> Unit = AudioWire::negotiate,
    stream: suspend AudioSession.(D) -> Unit) {
    socket.use {
        connected(socket)
        try {
            socket.connect(InetSocketAddress("127.0.0.1", endpoint.port), 2000)
            socket.tcpNoDelay = true
            val session = AudioSession(socket, AudioWire(endpoint), socket.source().buffer(), socket.sink().buffer())
            session.sink.timeout().timeout(250, TimeUnit.MILLISECONDS)
            val device = try { open() } catch (error: Exception) {
                session.wire.unavailable(session.sink)
                throw error
            }
            device.use {
                session.request(device)
                negotiate(session.wire, session.source)
                currentCoroutineContext().ensureActive()
                session.stream(device)
            }
        } finally { connected(null) }
    }
}
