package com.blent

import kotlinx.coroutines.asCoroutineDispatcher
import kotlinx.coroutines.withContext
import java.util.concurrent.Executors

/** The scaled pipeline borrows the encoder until its original EGL retirement is confirmed. */
internal suspend fun <T> withCameraRenderResources(plan: CameraGeometry, attempt: CameraResources,
    action: suspend (CameraResources, CameraResources) -> T): T {
    if (plan.capture == plan.output) return action(attempt, attempt)
    return cameraRenderLane {
        val pipeline = attempt.child()
        val encoder = attempt.child()
        try {
            attempt.own {
                // Keep the encoder and its input surface owned by this callback
                // if retirement of the EGL window was not confirmed.
                pipeline.close()
                encoder.close()
            }
            attempt.interrupt { pipeline.cancel() }
            action(pipeline, encoder)
        } finally { pipeline.close() }
    }
}

/** EGL stays current on this original thread across Camera2 startup suspensions and device retirement. */
internal suspend fun <T> cameraRenderLane(action: suspend () -> T): T {
    val original = java.util.concurrent.atomic.AtomicReference<Thread>()
    val executor = Executors.newSingleThreadExecutor { work ->
        Thread(work, "Blent-camera-render").also(original::set)
    }
    val dispatcher = executor.asCoroutineDispatcher()
    return try {
        withContext(dispatcher) { action() }
    } finally {
        dispatcher.close()
        original.get()?.let(::joinRenderThread)
    }
}

internal fun joinRenderThread(thread: Thread) {
    var interrupted = false
    while (thread.isAlive) try {
        thread.join()
    } catch (_: InterruptedException) {
        interrupted = true
    }
    if (interrupted) Thread.currentThread().interrupt()
}
