package com.blent

import android.os.Process
import android.os.SystemClock
import com.blent.connection.*
import java.io.DataInputStream
import java.io.DataOutputStream
import java.io.InputStream
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.ServerSocket
import java.net.Socket
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.*
import kotlinx.coroutines.channels.Channel
import org.json.JSONObject

private const val BLOCK = 4096
private const val SAMPLES = 256
private val sizes = intArrayOf(64, 1024, BLOCK, 127)

private fun now() = SystemClock.elapsedRealtime()

/** Fixture-only framed source fixes the completion sizes while production stream
 * workers still own each OS socket read and the actual cancellation fence. */
private class ProfileInput(socket: Socket, private val wake: Channel<Unit>) : InputStream() {
    private val source = DataInputStream(socket.getInputStream())
    val entered = AtomicInteger()

    override fun read(): Int = error("Expected a bounded producer read")

    override fun read(bytes: ByteArray, offset: Int, length: Int): Int {
        entered.incrementAndGet()
        wake.trySend(Unit)
        val count = source.readInt()
        check(count in 1..length)
        source.readFully(bytes, offset, count)
        return count
    }
}

/** Synthetic one-receipt endpoint. Refusal retains the original payload in the
 * producer, and exact reference/byte checks verify retry and transfer. */
private class FlowEndpoint : ConnectionEndpoints {
    val lease = ConnectionResourceLease(ConnectionTicket(1, ConnectionPeer.parse("a".repeat(64))),
        ConnectionManagement.Key(ConnectionManagement.Resource.DISPLAY, 1, 1), 1)
    private var denied: ByteArray? = null
    var accepting = false
    var count = 0; private set
    var refused = 0; private set
    var acceptedBytes = 0L; private set

    override fun offer(
        lease: ConnectionResourceLease, channel: Int, bytes: ByteArray, returnTo: ConnectionProducerReturn?,
    ): Boolean {
        check(lease === this.lease && channel == ConnectionWire.CONTROL)
        check(denied == null || denied === bytes)
        if (!accepting) {
            denied = bytes
            refused++
            return false
        }
        check(denied === bytes && bytes.size == sizes[count % sizes.size])
        check(bytes.all { it == (count % 251).toByte() })
        denied = null
        count++
        acceptedBytes += bytes.size
        return true
    }

    override fun nextEvent(): ConnectionSessionEvent? = error("Unexpected event")
    override fun prepared(lease: ConnectionResourceLease, now: Long) = error("Unexpected preparation")
    override fun permissionRequired(lease: ConnectionResourceLease, now: Long) = error("Unexpected permission request")
    override fun reject(lease: ConnectionResourceLease, outcome: ConnectionManagement.Outcome) = error("Unexpected rejection")
    override fun cancel(lease: ConnectionResourceLease, reason: ConnectionManagement.Reason) = error("Unexpected endpoint cancellation")
    override fun current(lease: ConnectionResourceLease): Boolean = error("Unexpected endpoint lookup")
    override fun read(lease: ConnectionResourceLease, channel: Int, maxBytes: Int): ConnectionChannelRead? = error("Unexpected consumer read")
    override fun consumed(lease: ConnectionResourceLease, channel: Int, receipt: ConnectionChannelRead) = error("Unexpected consumer acknowledgement")
    override fun nativeRetired(lease: ConnectionResourceLease) = error("Retirement belongs to the stream owner")
}

private class FlowRun(
    private val input: ProfileInput,
    private val io: StreamConnectionIo,
    private val writer: DataOutputStream,
    private val wake: Channel<Unit>,
) {
    private val endpoint = FlowEndpoint()
    private val producer = LocalChannelProducer(BLOCK, 5000)
    private var waitCalls = 0

    private suspend fun waitHint() {
        waitCalls++
        awaitConnectionWake(wake, 20)
    }

    private suspend fun completion(): ConnectionIoCompletion {
        while (true) {
            io.poll()?.let { return it }
            waitHint()
        }
    }

    private fun advance() = producer.advance(endpoint, endpoint.lease, ConnectionWire.CONTROL, io, now())

    private fun payload(index: Int) {
        val size = sizes[index % sizes.size]
        writer.writeInt(size)
        writer.write(ByteArray(size) { (index % 251).toByte() })
        writer.flush()
    }

    private suspend fun active() {
        advance()
        repeat(SAMPLES) { index ->
            val start = now()
            payload(index)
            val done = completion()
            check(done.count == sizes[index % sizes.size])
            producer.complete(done, false, now())
            endpoint.accepting = false
            advance()
            advance()
            check(io.poll() == null && input.entered.get() == index + 1)
            endpoint.accepting = true
            advance()
            delay((start + 8 - now()).coerceAtLeast(0))
        }
        while (input.entered.get() != SAMPLES + 1) waitHint()
    }

    private suspend fun retire() {
        io.stop()
        withTimeout(5000) { while (!io.retired()) waitHint() }
        io.closeFailure()?.let { throw it }
    }

    suspend fun measure(): JSONObject {
        val started = SystemClock.elapsedRealtimeNanos()
        val retirementNs: Long
        try {
            withTimeout(20_000) { active() }
        } finally {
            val retiring = SystemClock.elapsedRealtimeNanos()
            withContext(NonCancellable) { retire() }
            retirementNs = SystemClock.elapsedRealtimeNanos() - retiring
        }
        producer.complete(checkNotNull(io.poll()), true, now())
        check(io.poll() == null && endpoint.count == SAMPLES && endpoint.refused == 2 * SAMPLES)
        return JSONObject().put("samples", endpoint.count).put("accepted_bytes", endpoint.acceptedBytes)
            .put("refusals", endpoint.refused).put("native_reads", input.entered.get())
            .put("wait_calls", waitCalls).put("cancellation_retired", true).put("retirement_ns", retirementNs)
            .put("elapsed_ns", SystemClock.elapsedRealtimeNanos() - started)
    }
}

private fun openFlow(socket: Socket, wake: Channel<Unit>): Pair<ProfileInput, StreamConnectionIo> {
    try {
        val input = ProfileInput(socket, wake)
        return input to StreamConnectionIo(input, socket.getOutputStream(), socket, { wake.trySend(Unit) })
    } catch (failure: Exception) {
        socket.close()
        throw failure
    }
}

private suspend fun flow(): JSONObject {
    val address = InetAddress.getLoopbackAddress()
    return ServerSocket(0, 1, address).use { listener ->
        listener.soTimeout = 5000
        Socket().use { peer ->
            peer.connect(InetSocketAddress(address, listener.localPort), 5000)
            peer.tcpNoDelay = true
            val writer = DataOutputStream(peer.getOutputStream())
            val wake = Channel<Unit>(Channel.CONFLATED)
            try {
                val (input, io) = openFlow(listener.accept(), wake)
                FlowRun(input, io, writer, wake).measure()
            } finally { wake.close() }
        }
    }
}

internal fun measureConnectionFlow(): JSONObject = runBlocking {
    val before = settledAllocationStats()
    val result = flow().put("after", allocationRuntimeStats())
    val settled = settledAllocationStats()
    JSONObject().put("source", ProfileBuild.SOURCE_ID)
        .put("pid", Process.myPid()).put("process_started_ms", Process.getStartElapsedRealtime())
        .put("flow", result.put("before", before).put("settled_after", settled)
            .put("memory_settled", connectionMemory()))
}
