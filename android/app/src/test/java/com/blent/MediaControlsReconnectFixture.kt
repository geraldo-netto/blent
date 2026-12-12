package com.blent

import com.blent.connection.*
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow

/** T1242: production consent/consumer composition; explicit synthetic transport
 * and native completion gates. No Android device or process-death evidence. */
internal class MediaControlsReconnectFixture : AutoCloseable {
    class Transport(val report: (ConnectionWorkerEvent) -> Unit) : ConnectionWorker {
        val released = CompletableDeferred<Unit>()
        val commands = CopyOnWriteArrayList<ConnectionWorkerCommand>()
        override suspend fun execute() = awaitCancellation()
        override fun cancel() {}
        override suspend fun retire() = released.await()
        override fun command(value: ConnectionWorkerCommand) = commands.add(value)
    }

    class NativeRun(val report: (String) -> Unit) : LifecycleRun {
        val released = CompletableDeferred<Unit>()
        @Volatile var started = false
        val cancellations = AtomicInteger()
        @Volatile var retired = false
        override suspend fun execute() { started = true; awaitCancellation() }
        override fun cancel() { cancellations.incrementAndGet() }
        override suspend fun retire() { released.await(); retired = true }
    }

    val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
    val transports = CopyOnWriteArrayList<Transport>()
    val connection = ConnectionBinding(scope, { _, report -> Transport(report).also(transports::add) })
    val runs = List(3) { CopyOnWriteArrayList<NativeRun>() }
    var microphonePermission = true
    val adbCamera = MutableStateFlow<CameraEndpoint?>(null)
    val adbAudio = List(2) { MutableStateFlow<AudioEndpoint?>(null) }
    val camera = CameraBinding({ 0 }, { error("T1242 unexpected legacy permission") }, { true },
        { _, _, _, report -> native(0, report) }, adbCamera, scope, {})
    val microphone = audio(1)
    val speakers = audio(2)
    val prompts = LocalPermissionPrompts()
    val requested = CopyOnWriteArrayList<LocalPermissionPrompt>()
    private val cameraAccess = ConnectionCameraAccess(connection)
    private val cameraObservation = MediaAccessObservation(cameraAccess.offers, cameraAccess.captures, camera::hasPermission,
        camera::useTarget, prompts, scope, ::CameraCaptureTarget)
    private val microphoneObservation = audioObservation(microphone, ConnectionManagement.Resource.MICROPHONE)
    private val speakerObservation = audioObservation(speakers, ConnectionManagement.Resource.SPEAKERS)
    val cameraPolicy get() = cameraObservation.policy
    val microphonePolicy get() = microphoneObservation.policy
    val speakerPolicy get() = speakerObservation.policy

    private fun audioObservation(binding: AudioBinding, resource: ConnectionManagement.Resource): MediaAccessObservation<AudioAccessOffer, AudioEndpoint, AudioConsumerTarget> {
        val access = ConnectionAudioAccess(connection, resource)
        return MediaAccessObservation(access.offers, access.captures, binding::hasPermission,
            binding::useTarget, prompts, scope, ::AudioConsumerTarget)
    }

    init {
        prompts.attach { requested.add(it); true }
        camera.start(); microphone.start(); speakers.start()
        cameraPolicy.foreground(true); microphonePolicy.foreground(true); speakerPolicy.foreground(true)
    }

    private fun native(index: Int, report: (String) -> Unit) = NativeRun(report).also(runs[index]::add)

    private fun audio(direction: Int) = AudioBinding(AudioPreferences(),
        { error("T1242 unexpected legacy permission") }, { direction == 2 || microphonePermission },
        { _, _, report -> native(direction, report) }, adbAudio[direction - 1], scope, {}, direction, {})

    fun connect(): Transport {
        connection.connect(ConnectionWorkerSpec("T1242 synthetic transport"))
        return transports.last().also(::offer)
    }

    fun offer(worker: Transport) {
        worker.report(ConnectionWorkerEvent.Peer(cameraLease().connection, ConnectionPeer.parse("cd".repeat(32)), true))
        worker.report(ConnectionWorkerEvent.State(ConnectionWorkerPhase.AUTHENTICATED))
        worker.report(ConnectionWorkerEvent.MediaOffered(MediaOffer(cameraLease(), cameraProfile(), false)))
        audioOffer(worker, ConnectionManagement.Resource.MICROPHONE)
        audioOffer(worker, ConnectionManagement.Resource.SPEAKERS)
    }

    private fun audioOffer(worker: Transport, resource: ConnectionManagement.Resource) {
        val route = audioRoute(resource)
        worker.report(ConnectionWorkerEvent.MediaOffered(MediaOffer(route.lease, route.profile, false)))
    }

    fun admit(worker: Transport) {
        worker.report(ConnectionWorkerEvent.MediaRouteReady(cameraRoute()))
        worker.report(ConnectionWorkerEvent.MediaRouteReady(audioRoute(ConnectionManagement.Resource.MICROPHONE)))
        worker.report(ConnectionWorkerEvent.MediaRouteReady(audioRoute(ConnectionManagement.Resource.SPEAKERS)))
    }

    fun closed(worker: Transport, index: Int) {
        val events = listOf(ConnectionWorkerEvent.MediaClosed(cameraLease()),
            ConnectionWorkerEvent.MediaClosed(audioLease(ConnectionManagement.Resource.MICROPHONE)),
            ConnectionWorkerEvent.MediaClosed(audioLease(ConnectionManagement.Resource.SPEAKERS)))
        worker.report(events[index])
    }

    fun terminalCommands(worker: Transport) = worker.commands.filter {
        it is ConnectionWorkerCommand.MediaConsumerRetired || it is ConnectionWorkerCommand.MediaConsumerRetired
    }

    override fun close() {
        connection.disconnect()
        cameraObservation.retire()
        microphoneObservation.retire(); speakerObservation.retire()
        cameraPolicy.clear(); microphonePolicy.clear(); speakerPolicy.clear(); prompts.clear()
        camera.shutdown(); microphone.shutdown(); speakers.shutdown()
        runs.flatten().forEach { it.released.complete(Unit) }
        transports.forEach { it.released.complete(Unit) }
        scope.cancel()
        runBlocking { scope.coroutineContext[Job]!!.join() }
        check(runs.flatten().all { it.retired }) { "T1242 fixture leaked an original consumer" }
    }
}
