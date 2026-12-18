package com.blent.connection

import android.content.*
import android.os.*
import com.blent.*
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.*
import org.robolectric.Robolectric
import org.robolectric.RuntimeEnvironment

/** Real media service, Binder protocol, worker adapter and audio wire/renderer.
 * Native device and process-death notifications are controlled synthetic evidence. */
internal class JoinedAudioWorkerFixture(
    private val direction: Int = 2,
    val deaths: CopyOnWriteArrayList<IBinder.DeathRecipient> = CopyOnWriteArrayList(),
) {
    val controller = Robolectric.buildService(WorkerProbeService::class.java).create()
    val service = controller.get()
    val tasks = CopyOnWriteArrayList<MediaTask.Audio>()
    val commands = CopyOnWriteArrayList<Int>()
    private val resources = AudioResources()
    val audible = CompletableDeferred<Unit>()
    val captured = CompletableDeferred<Unit>()
    val readRelease = CompletableDeferred<Unit>()
    val started = AtomicInteger()
    @Volatile var holdRead = false
    @Volatile var clockAvailable = true
    val writeRelease = CompletableDeferred<Unit>()
    @Volatile var holdWrite = false
    val release = CompletableDeferred<Unit>()
    val cleanup = CompletableDeferred<Unit>()
    val failed = CompletableDeferred<Unit>()
    val opened = AtomicInteger()
    val written = AtomicInteger()
    val closes = AtomicInteger()
    val unbound = AtomicInteger()
    @Volatile var alive = true
    @Volatile var exitRequested = false
    @Volatile var failure: String? = null
    @Volatile var failRetirement = false
    @Volatile var acceptExit = true
    var next: JoinedAudioWorkerFixture? = null
    private var remote: IBinder? = null
    private val player = object : SpeakerDevice {
        override val paused = false
        override suspend fun awaitReady() = awaitCancellation()
        override fun start() {}
        override fun description() = "joined synthetic speakers"
        override suspend fun write(samples: ShortArray, at: Long, discontinuity: Boolean): SpeakerWrite {
            written.incrementAndGet()
            if (samples.any { it != 0.toShort() }) {
                audible.complete(Unit)
                if (holdWrite) withContext(NonCancellable) { writeRelease.await() }
            }
            delay(2); return SpeakerWrite.Written
        }
        override fun close() { closes.incrementAndGet() }
    }
    private val microphone = object : MicrophoneDevice {
        override val capabilities = 7
        override val aecEnabled = false
        override val actualRoute: String? = null
        private var reads = 0L
        override fun start() { started.incrementAndGet() }
        override fun clockSample() = if (clockAvailable) AudioClockSample(7, reads * 480, 1000000000 + reads * 10000000) else null
        override suspend fun read(output: ShortArray) {
            check(started.get() == 1)
            captured.complete(Unit)
            if (holdRead) withContext(NonCancellable) { readRelease.await() }
            delay(10); org.robolectric.shadows.ShadowSystemClock.advanceBy(java.time.Duration.ofMillis(10))
            output.fill(1234); reads++
        }
        override fun close() { closes.incrementAndGet() }
    }
    private val endpoint = object : Binder() {
        override fun isBinderAlive() = alive
        override fun linkToDeath(recipient: IBinder.DeathRecipient, flags: Int) { deaths.add(recipient) }
        override fun unlinkToDeath(recipient: IBinder.DeathRecipient, flags: Int) = deaths.remove(recipient)
        override fun onTransact(code: Int, data: Parcel, reply: Parcel?, flags: Int): Boolean {
            commands.add(code)
            val result = checkNotNull(remote).transact(code, data, reply, flags)
            if (code == WorkerIpc.EXIT) { exitRequested = true; finishDeath() }
            return result
        }
    }
    val context = object : ContextWrapper(RuntimeEnvironment.getApplication()) {
        override fun getApplicationContext(): Context = this
        override fun bindService(intent: Intent, connection: ServiceConnection, flags: Int): Boolean {
            check(intent.component?.className == (if (direction == 1) MicrophoneWorkerService::class.java.name else SpeakerWorkerService::class.java.name))
            remote = service.onBind(intent)
            connection.onServiceConnected(intent.component, endpoint)
            return true
        }
        override fun unbindService(connection: ServiceConnection) { unbound.incrementAndGet() }
    }
    init { service.factory = { task, _, report -> native(task as MediaTask.Audio, report) } }
    private fun native(task: MediaTask.Audio, report: (WorkerEvent) -> Unit): LifecycleRun {
        tasks.add(task)
        return object : LifecycleRun {
            override suspend fun execute() {
                failure?.let { failed.complete(Unit); error(it) }
                media(task, report)
            }
            override fun cancel() { resources.cancel() }
            override suspend fun retire() {
                release.await()
                if (failRetirement) error("synthetic native release failed")
                cleanup.complete(Unit)
                finishDeath()
            }
        }
    }
    private suspend fun media(task: MediaTask.Audio, report: (WorkerEvent) -> Unit) {
        if (direction == 1) AudioCapture(context) { _, _ -> opened.incrementAndGet(); microphone }
            .run(task.endpoint, task.preferences, resources) { report(WorkerEvent.Status(it)) }
        else AudioPlayback(context) { _, _ -> opened.incrementAndGet(); player }
            .run(task.endpoint, task.preferences, resources::attach) { report(WorkerEvent.Status(it)) }
    }
    fun run(endpoint: AudioEndpoint, preferences: AudioPreferences, report: (String) -> Unit): LifecycleRun {
        if (!alive) return checkNotNull(next) { "No replacement native process fixture" }.run(endpoint, preferences, report)
        return AndroidWorkerRun(context, MediaTask.Audio(endpoint, preferences), report = {
            if (it is WorkerEvent.Status) report(it.text)
        }, graceMillis = 5, exitMillis = 4000)
    }
    private fun finishDeath() { if (exitRequested && cleanup.isCompleted && acceptExit) die() }
    fun die() { alive = false; deaths.forEach { it.binderDied() }; resources.cancel() }
    fun close() { readRelease.complete(Unit); writeRelease.complete(Unit); release.complete(Unit); die(); controller.destroy(); next?.close() }
}

internal typealias JoinedSpeakerWorkerFixture = JoinedAudioWorkerFixture
