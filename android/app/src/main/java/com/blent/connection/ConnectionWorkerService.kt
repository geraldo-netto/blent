package com.blent.connection

import android.app.Service
import android.content.Intent
import android.os.IBinder
import android.os.Parcel
import android.os.Process
import com.blent.WorkerServiceLifetime
import com.blent.WorkerServiceMode
import kotlinx.coroutines.*
import kotlinx.coroutines.channels.Channel

/** Private process adapter; Binder handles bounded metadata, never native work.
 * Every instance exits its process on destruction; one START is admitted in
 * that lifetime. The production factory leaves native setup on retained workers. */
open class ConnectionWorkerService : Service() {
    private val commands = Channel<ConnectionWorkerCommand>(32)
    private val events = Channel<ConnectionWorkerIpc.EncodedEvent>(32)
    private var maintenance = false
    private var controls: Job? = null
    private val lifetime = WorkerServiceLifetime(
        WorkerServiceMode.CONNECTION, ::terminate, ::ended, ::startControls, ::closeControls,
    )

    internal open fun createWorker(spec: ConnectionWorkerSpec, report: (ConnectionWorkerEvent) -> Unit): ConnectionWorker =
        AndroidConnectionFactory({ applicationContext }).create(spec, report)
    internal open fun createTrustWorker(request: SavedTrustRequest, report: (ConnectionWorkerEvent) -> Unit): ConnectionWorker =
        AndroidSavedTrustFactory({ applicationContext }).create(request, report)
    internal open fun terminate() { Process.killProcess(Process.myPid()) }

    private val binder = lifetime.binder({ data, flags ->
        ConnectionWorkerIpc.validate(data, ConnectionWorkerIpc.REQUEST, flags)
        ConnectionWorkerIpc.generation(data)
    }, ::command, ::rejected)

    private fun rejected(code: Int, flags: Int, error: Exception) {
        android.util.Log.e("BlentConnectionWorker",
            "Rejected IPC code=$code flags=$flags (${error.javaClass.simpleName.take(80)})")
    }

    private fun command(code: Int, revision: Long, data: Parcel): Boolean {
        if (revision != lifetime.generation) return false
        when (code) {
            ConnectionWorkerIpc.START -> return start(data, false)
            ConnectionWorkerIpc.START_TRUST -> return start(data, true)
            ConnectionWorkerIpc.CONTROL -> control(data)
            ConnectionWorkerIpc.STOP -> { ConnectionWorkerIpc.end(data); lifetime.stop() }
            ConnectionWorkerIpc.EXIT -> { ConnectionWorkerIpc.end(data); terminate() }
            else -> return false
        }
        return true
    }

    private fun start(data: Parcel, trust: Boolean): Boolean {
        val create = factory(ConnectionWorkerIpc.bytes(data), trust)
        val remote = requireNotNull(data.readStrongBinder())
        ConnectionWorkerIpc.end(data)
        if (!admit(trust)) return false
        maintenance = trust
        lifetime.start(remote, { deliver(remote) }, create)
        return true
    }

    private fun factory(bytes: ByteArray, trust: Boolean): () -> ConnectionWorker {
        if (trust) {
            val request = SavedTrustCodec.request(bytes)
            return { createTrustWorker(request, ::publish) }
        }
        val spec = ConnectionWorkerCodec.spec(bytes)
        return { createWorker(spec, ::publish) }
    }

    private fun admit(trust: Boolean): Boolean {
        if (trust) return lifetime.admit()
        if (maintenance && lifetime.admitted) return false
        check(lifetime.admit())
        return true
    }

    private fun control(data: Parcel) {
        val value = ConnectionWorkerCodec.command(ConnectionWorkerIpc.bytes(data))
        ConnectionWorkerIpc.end(data)
        check(lifetime.admitted && !lifetime.finished)
        check(!lifetime.stopped || value.isConsumerRetirement())
        check(commands.trySend(value).isSuccess)
    }

    private fun startControls(owned: ConnectionWorker) {
        controls = lifetime.launch { controls(owned) }
    }

    private fun closeControls() {
        commands.close()
        controls?.cancel()
    }

    private suspend fun controls(owned: ConnectionWorker) {
        try {
            for (value in commands) {
                if (lifetime.stopped && !value.isConsumerRetirement()) continue
                check(owned.command(value)) { "Connection control backlog exceeded" }
            }
        } catch (error: Exception) { if (error !is CancellationException) terminate() }
    }
    private suspend fun deliver(remote: IBinder) {
        for (event in events) event.send(remote, lifetime.generation)
    }

    private fun publish(event: ConnectionWorkerEvent) {
        try {
            val encoded = ConnectionWorkerIpc.EncodedEvent(event)
            check(events.trySend(encoded).isSuccess) { "Connection event backlog exceeded" }
        } catch (_: Exception) { terminate() }
    }
    private fun ended(completion: com.blent.WorkerCompletion) {
        val failure = completion.failure
        publish(ConnectionWorkerEvent.Ended(failure?.message?.replace('\u0000', '?')?.take(512)))
    }

    override fun onBind(intent: Intent): IBinder =
        lifetime.bind(intent.getLongExtra("connection_generation", 0), binder)

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int) = START_NOT_STICKY
    override fun onUnbind(intent: Intent): Boolean { terminate(); return false }
    override fun onDestroy() {
        try { lifetime.destroy { commands.close(); events.close() } }
        finally { super.onDestroy() }
    }
}
