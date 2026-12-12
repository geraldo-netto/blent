package com.blent.connection

import com.blent.AudioConsumerTarget
import com.blent.MediaConsumerAuthority
import com.blent.connection.ConnectionManagement.Resource
import com.blent.MediaLocalConsent
import com.blent.CameraCaptureTarget
import com.blent.LifecycleRun
import com.blent.ResourceLane
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow

/** Process-owned UI controller. Native work belongs to the injected worker;
 * The factory must be lazy: no native work before execute.
 * ResourceLane retains ownership through execution AND actual retirement.
 * Public actions serialize independently from event/reducer callbacks, avoiding
 * lock inversion with the lane's factory, completion and deadline callbacks. */
internal class ConnectionBinding(
    scope: CoroutineScope,
    private val create: (ConnectionWorkerSpec, (ConnectionWorkerEvent) -> Unit) -> ConnectionWorker,
    cleanupNoticeMs: Long = 5000,
    private val access: ConnectionAccess = ConnectionAccess(),
    cutOffDisplay: () -> Unit = {},
) {
    private class Target<T>(private val project: (MediaRoute, MediaConsumerAuthority) -> T) {
        val state = MutableStateFlow<T?>(null)
        fun bind(resource: Resource, send: (ConnectionWorkerCommand) -> Boolean) =
            BoundTarget(state, ConnectionMediaConsumerSession(ConsentConsumerCommands(resource), send, project = project))
    }

    private class BoundTarget<T>(
        private val state: MutableStateFlow<T?>,
        val session: ConnectionMediaConsumerSession<MediaRoute, T>,
    ) {
        fun project(shown: ConsentMediaChoice?, received: MediaRoute?) {
            val route = (shown as? ConsentMediaRouteChoice)?.route
            if (route == null) {
                session.clear()
                state.value = null
            } else if (route === received) {
                state.value = session.admitted(route)
            }
        }
    }

    private class Attempt(val token: Any, targets: Map<Resource, Target<*>>) {
        @Volatile var worker: ConnectionWorker? = null
        val media = targets.mapValues { (resource, target) -> target.bind(resource) { worker?.command(it) == true } }
        fun stopMedia() { media.values.forEach { it.session.stop() } }
        suspend fun retireMedia() { media.values.forEach { it.session.retire() } }
    }

    private val projectionGate = Any()
    private val presentation = ConnectionPresentation(cutOffDisplay)
    val state = presentation.state
    private val camera = Target { route, authority -> CameraCaptureTarget(ConnectionCameraTarget.endpoint(route), authority) }
    private val microphone = Target { route, authority -> AudioConsumerTarget(ConnectionAudioTarget.endpoint(route), authority) }
    private val speakers = Target { route, authority -> AudioConsumerTarget(ConnectionAudioTarget.endpoint(route), authority) }
    private val targets = mapOf(Resource.CAMERA to camera, Resource.MICROPHONE to microphone, Resource.SPEAKERS to speakers)
    val cameraTarget = camera.state.asStateFlow()
    val microphoneTarget = microphone.state.asStateFlow()
    val speakersTarget = speakers.state.asStateFlow()
    private val lane = ResourceLane(scope, ::cleanup, cleanupNoticeMs)
    @Volatile private var current: Attempt? = null

    private fun cleanup(text: String) {
        if (lane.error != null) current?.let { presentation.ended(it.token, text) }
        presentation.cleanup(text)
    }

    @Synchronized fun connect(spec: ConnectionWorkerSpec) {
        try { lane.checkAvailable() }
        catch (failure: Exception) { presentation.cleanup(failure.message ?: "USB cleanup incomplete."); return }
        current?.stopMedia()
        val attempt = synchronized(projectionGate) {
            Attempt(presentation.begin(), targets).also { current = it; clearTargets() }
        }
        lane.replace({ open(attempt, spec) }, {
            attempt.stopMedia()
            presentation.ended(attempt.token, it?.message)
            clearTarget(attempt)
            if (attempt.worker == null) presentation.retired(attempt.token)
        })
    }

    private fun receive(attempt: Attempt, event: ConnectionWorkerEvent) {
        presentation.event(attempt.token, event)
        if (event is ConnectionWorkerEvent.MediaClosed) attempt.media.getValue(event.lease.key.resource).session.closed(event.lease)
        if (event is ConnectionWorkerEvent.Ended) attempt.stopMedia()
        projectMedia(attempt, (event as? ConnectionWorkerEvent.MediaRouteReady)?.route)
    }

    private fun clearTargets() {
        targets.values.forEach { it.state.value = null }
    }

    private fun clearTarget(attempt: Attempt) {
        synchronized(projectionGate) { if (current === attempt) clearTargets() }
    }

    private fun projectMedia(attempt: Attempt, received: MediaRoute?) = synchronized(projectionGate) {
        for ((resource, target) in attempt.media) {
            if (current !== attempt) break
            target.project(state.value.media[resource], received)
        }
    }

    private fun open(attempt: Attempt, spec: ConnectionWorkerSpec): LifecycleRun {
        val worker = create(spec) { receive(attempt, it) }
        attempt.worker = worker
        presentation.started(attempt.token)
        val run = object : LifecycleRun {
            override suspend fun execute() = worker.execute()
            override fun cancel() { attempt.stopMedia(); worker.cancel() }
            override suspend fun retire() {
                worker.retire()
                attempt.retireMedia()
                presentation.retired(attempt.token)
            }
        }
        return access.guard(ConnectionUse.CONNECTION, run)
    }

    @Synchronized fun disconnect() {
        current?.let { it.stopMedia(); presentation.stop(it.token) }
        clearTargets()
        lane.stop()
    }

    @Synchronized fun decide(choice: ConnectionChoice, allow: Boolean, remember: Boolean): Boolean {
        val attempt = current ?: return false
        val command = presentation.decide(attempt.token, choice, allow, remember) ?: return false
        return send(attempt, command)
    }

    @Synchronized fun revoke(choice: ConnectionChoice): Boolean {
        val attempt = current ?: return false
        val command = presentation.revoke(attempt.token, choice) ?: return false
        attempt.stopMedia()
        clearTargets()
        return send(attempt, command)
    }

    fun mediaChoice(choice: ConsentMediaChoice, context: MediaLocalConsent): Boolean {
        val attempt = current ?: return false
        val command = presentation.mediaChoice(attempt.token, choice, context) ?: return false
        return send(attempt, command)
    }

    fun mediaPermission(choice: ConsentMediaChoice, granted: Boolean, context: MediaLocalConsent): Boolean {
        val attempt = current ?: return false
        val command = presentation.mediaPermission(attempt.token, choice, granted, context) ?: return false
        return send(attempt, command)
    }

    private fun send(attempt: Attempt, command: ConnectionWorkerCommand): Boolean = try {
        check(attempt.worker?.command(command) == true) { "USB command rejected; reconnect to try again." }
        true
    } catch (failure: Exception) {
        controlFailed(attempt, failure)
        false
    }

    /** Replacement selection and failure cutoff share the public-action gate.
     * Command delivery stays outside it; an old result owns no newer lane. */
    @Synchronized private fun controlFailed(attempt: Attempt, failure: Exception) {
        attempt.stopMedia()
        clearTarget(attempt)
        presentation.ended(attempt.token, failure.message ?: "USB command failed.")
        // Presentation observers may select a replacement reentrantly.
        if (current === attempt) lane.stop()
    }
}
