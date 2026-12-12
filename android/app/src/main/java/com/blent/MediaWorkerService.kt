package com.blent

import android.app.Service
import android.content.Intent
import android.os.*
import android.view.Surface
import kotlinx.coroutines.*

/** One private process, one admitted native owner. Binder control never calls
 * native media operations. Process exit, not a timeout, proves forced retirement. */
abstract class MediaWorkerService : Service() {
    private val events = WorkerMailbox()
    private val lifetime = WorkerServiceLifetime<LifecycleRun>(
        WorkerServiceMode.MEDIA, ::terminate, { result ->
            val message = result.failure?.let { it.message ?: it.javaClass.simpleName }
            publish(WorkerEvent.Ended(message, result.released))
        },
    )
    internal abstract fun accepts(task: MediaTask): Boolean
    internal open fun createRun(task: MediaTask, surface: Surface?, report: (WorkerEvent) -> Unit): LifecycleRun =
        LocalMediaRuns.create(this, task, surface, report)
    internal open fun terminate() { Process.killProcess(Process.myPid()) }

    private val binder = lifetime.binder({ data, _ ->
        WorkerIpc.validate(data, WorkerIpc.REQUEST)
        data.readLong()
    }, ::command)

    private fun command(code: Int, revision: Long, data: Parcel): Boolean {
        if (code == WorkerIpc.START) { start(revision, data); return true }
        if (revision != lifetime.generation) return false
        when (code) {
            WorkerIpc.STOP -> lifetime.stop()
            WorkerIpc.EXIT -> terminate()
            else -> return false
        }
        return true
    }

    private fun start(revision: Long, data: Parcel) {
        check(revision == lifetime.generation && revision > 0 && lifetime.admit())
        val task = MediaTaskJson.decode(requireNotNull(data.readString()))
        require(accepts(task)) { "Wrong resource process" }
        val remote = requireNotNull(data.readStrongBinder())
        val surface = readSurface(data)
        lifetime.start(remote, { deliver(remote, revision) }, { createRun(task, surface, ::publish) }, { surface?.release() })
    }

    private fun readSurface(data: Parcel): Surface? = when (data.readInt()) {
        0 -> null
        1 -> Surface.CREATOR.createFromParcel(data)
        else -> error("Invalid Surface marker")
    }

    private suspend fun deliver(remote: IBinder, revision: Long) {
        while (currentCoroutineContext().isActive) WorkerIpc.event(remote, revision, events.receive().text)
    }

    private fun publish(event: WorkerEvent) {
        try { check(events.offer(event)) }
        catch (_: Exception) { terminate() }
    }
    override fun onBind(intent: Intent): IBinder =
        lifetime.bind(intent.getLongExtra("worker_generation", 0), binder)

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int) = START_NOT_STICKY
    override fun onUnbind(intent: Intent): Boolean { terminate(); return false }
    override fun onDestroy() {
        try { lifetime.destroy { events.close() } }
        finally { super.onDestroy() }
    }
}

class DisplayWorkerService : MediaWorkerService() { override fun accepts(task: MediaTask) = task is MediaTask.Display }
class CameraWorkerService : MediaWorkerService() { override fun accepts(task: MediaTask) = task is MediaTask.Camera }
class MicrophoneWorkerService : MediaWorkerService() { override fun accepts(task: MediaTask) = task is MediaTask.Audio && task.endpoint.direction == 1 }
class SpeakerWorkerService : MediaWorkerService() { override fun accepts(task: MediaTask) = task is MediaTask.Audio && task.endpoint.direction == 2 }
class MetadataWorkerService : MediaWorkerService() { override fun accepts(task: MediaTask) = task is MediaTask.Metadata }
class PowerWorkerService : MediaWorkerService() { override fun accepts(task: MediaTask) = task is MediaTask.Wake }
