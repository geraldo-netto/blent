package com.blent

import android.content.Context
import android.view.Surface
import kotlinx.coroutines.*

/** Native ownership factory, used exclusively inside a private worker process. */
internal object LocalMediaRuns {
    fun create(context: Context, task: MediaTask, surface: Surface?, report: (WorkerEvent) -> Unit): LifecycleRun = when (task) {
        is MediaTask.Audio -> audio(context, task, report)
        is MediaTask.Camera -> camera(context, task, report)
        is MediaTask.Display -> display(task, requireNotNull(surface), report)
        is MediaTask.Metadata -> metadata(task, report)
        is MediaTask.Wake -> PowerWakeRun(task, { AndroidWakeHandles.cpu(context) }, { AndroidWakeHandles.wifi(context) }) {
            report(WorkerEvent.WakeReady(task.cpu, task.wifi))
        }
    }
    private fun audio(context: Context, task: MediaTask.Audio, report: (WorkerEvent) -> Unit): LifecycleRun {
        val resources = AudioResources()
        val status = { text: String -> report(WorkerEvent.Status(text)) }
        return object : LifecycleRun {
            override suspend fun execute() {
                if (task.endpoint.direction == 1) AudioCapture(context).run(task.endpoint, task.preferences, resources, status)
                else AudioPlayback(context).run(task.endpoint, task.preferences, resources::attach, status)
            }
            override fun cancel() = resources.cancel()
            override suspend fun retire() = resources.cancel()
        }
    }
    private fun camera(context: Context, task: MediaTask.Camera, report: (WorkerEvent) -> Unit): LifecycleRun =
        CameraWorkerRun({ report(WorkerEvent.Status(it)) }) { resources ->
            CameraCapture(context).run(task.endpoint, task.lens, task.rotation, resources)
        }
    private fun metadata(task: MediaTask.Metadata, report: (WorkerEvent) -> Unit) = object : LifecycleRun {
        override suspend fun execute() {
            val text = if (task.shellVersion != 0) MetadataQueries.lane.query { decoderReport(task.shellVersion) } ?: formatDecoderReport(task.shellVersion, null)
                else DecoderCapabilities.report(task.width, task.height, task.fps).toString()
            report(WorkerEvent.Result(text))
        }
        override fun cancel() {}
        override suspend fun retire() {}
    }
    private fun display(task: MediaTask.Display, surface: Surface, report: (WorkerEvent) -> Unit): LifecycleRun {
        val receiver = VideoReceiver(initialRoutes = task.routes)
        receiver.smoothVideo = task.smoothVideo
        receiver.setStreamFormat(task.format)
        receiver.setNativeSurface(surface)
        return DisplayWorkerRun(receiver, report)
    }
}

internal class CameraWorkerRun(
    private val status: (String) -> Unit,
    private val capture: suspend (CameraResources) -> Unit,
) : LifecycleRun {
    private val resources = CameraResources()

    override suspend fun execute() = coroutineScope {
        val observation = launch { resources.startupStatus.collect { if (it != null) status(it) } }
        try { capture(resources) } finally { observation.cancel() }
    }

    override fun cancel() = resources.cancel()
    override suspend fun retire() = withContext(Dispatchers.IO) { resources.close() }
}

internal class DisplayWorkerRun(private val receiver: VideoReceiver, private val report: (WorkerEvent) -> Unit) : LifecycleRun {
    private var connected = false
    private val stopped = CompletableDeferred<Unit>()
    override suspend fun execute() = coroutineScope {
        if (stopped.isCompleted) return@coroutineScope
        receiver.observeConnection({ publish(true) }, { publish(false) })
        receiver.onFrameRendered = { if (it.current()) report(WorkerEvent.Rendered(it.sequence, it.decodeMicros, it.decoder)) }
        receiver.start()
        try { while (!stopped.isCompleted) { publish(); withTimeoutOrNull(1000) { stopped.await() } } }
        finally { receiver.stop() }
    }
    // Sample and enqueue together so the timer cannot publish older readiness after a transition.
    @Synchronized private fun publish(change: Boolean? = null) {
        connected = change ?: connected
        report(WorkerEvent.Display(connected, receiver.getFps(), receiver.getMbps(),
            CodecLifetime.startupStatus.value, CodecLifetime.retirementStatus.value, receiver.decoder.diagnostics.value))
    }
    override fun cancel() { stopped.complete(Unit); receiver.stop() }
    override suspend fun retire() {
        cancel()
        CodecLifetime.awaitIdle()
    }
}
