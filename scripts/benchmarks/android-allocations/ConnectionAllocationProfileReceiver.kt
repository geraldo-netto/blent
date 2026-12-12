package com.blent

import android.app.Activity
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.os.Debug
import android.os.Process
import android.os.SystemClock
import com.blent.connection.ConnectionDeadline
import com.blent.connection.ConnectionManagement
import com.blent.connection.ConnectionPeer
import com.blent.connection.ConnectionResourceState
import com.blent.connection.ConnectionSessionEvent
import com.blent.connection.ConnectionSessionLimits
import com.blent.connection.ConnectionSessionRunner
import com.blent.connection.ConnectionTicket
import com.blent.connection.ConnectionWait
import com.blent.connection.StreamConnectionIo
import com.blent.connection.TabletSession
import java.io.File
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.ServerSocket
import java.net.Socket
import java.util.concurrent.ArrayBlockingQueue
import java.util.concurrent.FutureTask
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.concurrent.thread
import org.json.JSONObject

/** Profile-only trigger. The production Activity keeps its existing lifecycle. */
class ConnectionAllocationProfileReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action != ACTION || !started.compareAndSet(false, true)) return
        val pending = goAsync()
        thread(name = "connection-allocation-profile") {
            try {
                writeProfile(context, intent.getBooleanExtra("flow", false))
                pending.resultCode = Activity.RESULT_OK
            } finally { pending.finish() }
        }
    }

    private fun writeProfile(context: Context, flow: Boolean) {
        val result = runCatching { if (flow) measureConnectionFlow() else ConnectionAllocationWorkload.measure() }
            .getOrElse { JSONObject().put("error", it.stackTraceToString()) }
        val temporary = File(context.filesDir, "$RESULT.tmp")
        temporary.writeText(result.toString(2))
        check(temporary.renameTo(File(context.filesDir, RESULT)))
    }

    private companion object {
        const val ACTION = "com.blent.PROFILE_CONNECTION_ALLOCATIONS"
        const val RESULT = "connection-allocations.json"
        val started = AtomicBoolean()
    }
}

internal const val CONNECTION_PROFILE_EXCHANGES = 256
internal const val CONNECTION_PROFILE_CAPACITY = 262_144
private const val ACTIVE_TIMEOUT_MS = 30_000L
private const val RETIRE_TIMEOUT_MS = 5_000L
private const val POLL_MS = 10L

private object ConnectionAllocationWorkload {
    fun measure(): JSONObject {
        val before = settledAllocationStats()
        val beforeMemory = connectionMemory()
        val started = SystemClock.elapsedRealtimeNanos()
        val measurement = measureLoopback(started)
        val settled = settledAllocationStats()
        return JSONObject().put("source", ProfileBuild.SOURCE_ID)
            .put("pid", Process.myPid()).put("process_started_ms", Process.getStartElapsedRealtime())
            .put("scope", "Production connection session, runner and stream workers on guest loopback; synthetic peer included")
            .put("workload", measurement.put("before", before).put("settled_after", settled)
                .put("memory_before", beforeMemory).put("memory_settled", connectionMemory()))
    }
}

private fun measureLoopback(started: Long): JSONObject {
    val loopback = InetAddress.getLoopbackAddress()
    return ServerSocket(0, 1, loopback).use { listener ->
        listener.soTimeout = RETIRE_TIMEOUT_MS.toInt()
        Socket().use { peer ->
            peer.connect(InetSocketAddress(loopback, listener.localPort), RETIRE_TIMEOUT_MS.toInt())
            peer.soTimeout = RETIRE_TIMEOUT_MS.toInt()
            peer.tcpNoDelay = true
            val socket = listener.accept()
            val wake = ArrayBlockingQueue<Unit>(1)
            val io = openProfileIo(socket, wake)
            profileTransport(io, peer, wake, started)
        }
    }
}

/** Transfer the accepted socket to production I/O. Setup failure before that
 * handoff closes the still-local socket. The production closer owns both directions. */
private fun openProfileIo(socket: Socket, wake: ArrayBlockingQueue<Unit>): StreamConnectionIo {
    try {
        socket.tcpNoDelay = true
        return StreamConnectionIo(socket.getInputStream(), socket.getOutputStream(), socket, { wake.offer(Unit) })
    } catch (failure: Exception) {
        socket.close()
        throw failure
    }
}

private fun profileTransport(
    io: StreamConnectionIo, peer: Socket, wake: ArrayBlockingQueue<Unit>, started: Long,
): JSONObject {
    val ticket = ConnectionTicket(1, ConnectionPeer.parse("a".repeat(64)))
    val limits = ConnectionSessionLimits(capacity = CONNECTION_PROFILE_CAPACITY)
    val session = TabletSession(ticket, limits, 0)
    val runner = ConnectionSessionRunner(session, io)
    val peerTask = FutureTask { ConnectionProfilePeer(peer).exchange() }
    val peerThread = thread(start = false, isDaemon = true, name = "connection-profile-peer") {
        peerTask.run()
        wake.offer(Unit)
    }
    val retirementNs: Long
    val active = try {
        peerThread.start()
        measureActive(session, runner, peerTask, wake, started)
    } finally { retirementNs = retireTransport(runner, peerThread, wake) }
    check(runner.retired() && io.retired())
    active.getJSONObject("counts").put("retired_transports", 1)
    return active.put("native_transport_retired", true)
        .put("peer_thread_retired", !peerThread.isAlive).put("retirement_ns", retirementNs)
        .put("retired_after", allocationRuntimeStats()).put("memory_retired", connectionMemory())
}

private fun measureActive(
    session: TabletSession, runner: ConnectionSessionRunner,
    peer: FutureTask<ConnectionPeerSample>, wake: ArrayBlockingQueue<Unit>, started: Long,
): JSONObject {
    val owner = ProfileSessionEvents()
    val deadline = SystemClock.elapsedRealtime() + ACTIVE_TIMEOUT_MS
    while (!peer.isDone || !owner.complete()) {
        val now = SystemClock.elapsedRealtime()
        check(now < deadline) { "Connection workload exceeded its active budget" }
        runner.advance(now)
        runner.failure()?.let { throw it }
        owner.drain(session)
        if (peer.isDone) {
            peer.get() // Surface a peer failure before waiting for absent events.
            if (owner.complete()) break
        }
        val next = runner.nextDeadline().combine(ConnectionDeadline.at(deadline))
        wake.poll(ConnectionWait.delayMs(now, next, POLL_MS), TimeUnit.MILLISECONDS)
    }
    check(session.nextEvent() == null)
    val measured = peer.get()
    return JSONObject().put("name", "connection-management-rejection")
        .put("startup_ns", measured.readyAtNs - started)
        .put("elapsed_ns", measured.finishedAtNs - measured.readyAtNs)
        .put("packets", measured.sentFrames + measured.receivedFrames)
        .put("counts", owner.counts(measured)).put("after", allocationRuntimeStats())
        .put("memory_after", connectionMemory())
}

private fun retireTransport(
    runner: ConnectionSessionRunner, peer: Thread, wake: ArrayBlockingQueue<Unit>,
): Long {
    val started = SystemClock.elapsedRealtimeNanos()
    runner.stop(SystemClock.elapsedRealtime())
    while (!runner.retired()) {
        runner.advance(SystemClock.elapsedRealtime())
        check(!runner.terminationRequired()) { "Native transport required containing-process retirement" }
        if (!runner.retired()) wake.poll(POLL_MS, TimeUnit.MILLISECONDS)
    }
    peer.join(RETIRE_TIMEOUT_MS)
    check(!peer.isAlive) { "Synthetic peer did not exit after transport retirement" }
    runner.failure()?.let { throw it }
    return SystemClock.elapsedRealtimeNanos() - started
}

private class ProfileSessionEvents {
    private var closing = 0
    private var retired = 0

    fun drain(session: TabletSession) {
        repeat(2) {
            val event = session.nextEvent() ?: return
            check(event is ConnectionSessionEvent.State)
            check(event.lease.key.resource == ConnectionManagement.Resource.DISPLAY && event.lease.key.generation == 1L)
            when (event.state) {
                ConnectionResourceState.CLOSING -> check(event.lease.key.request == (++closing).toLong())
                ConnectionResourceState.RETIRED -> check(event.lease.key.request == (++retired).toLong())
                ConnectionResourceState.ADMITTED -> error("Unavailable display was admitted")
            }
        }
    }

    fun complete(): Boolean = closing == CONNECTION_PROFILE_EXCHANGES && retired == CONNECTION_PROFILE_EXCHANGES

    fun counts(peer: ConnectionPeerSample): JSONObject = JSONObject()
        .put("started_transports", 1).put("capability_records", 1)
        .put("offers", peer.exchanges).put("unavailable_results", peer.exchanges)
        .put("revokes", peer.exchanges).put("revoked_results", peer.exchanges)
        .put("closing_events", closing).put("retired_events", retired)
        .put("sent_wire_frames", peer.sentFrames).put("received_wire_frames", peer.receivedFrames)
}

internal fun connectionMemory(): JSONObject {
    val java = Runtime.getRuntime()
    val memory = JSONObject().put("java_heap_used_bytes", java.totalMemory() - java.freeMemory())
        .put("native_heap_allocated_bytes", Debug.getNativeHeapAllocatedSize())
    val status = runCatching { File("/proc/self/status").readLines() }.getOrDefault(emptyList())
    for ((field, key) in listOf("VmRSS:" to "rss_kib", "VmHWM:" to "rss_high_water_kib")) {
        val value = status.firstOrNull { it.startsWith(field) }?.substringAfter(field)
            ?.trim()?.substringBefore(' ')?.toLongOrNull()
        memory.put(key, value ?: JSONObject.NULL)
    }
    return memory
}
