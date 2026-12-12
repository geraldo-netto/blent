package com.blent.connection

import com.blent.MediaLocalConsent

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow

/** Reference identity binds UI actions to one displayed choice, even when a
 * replacement private process starts its ticket counter at the same value. */
internal class ConnectionChoice(val ticket: ConnectionTicket, val tablet: ConnectionPeer)

/** Reference identity also distinguishes equal counters in replacement processes. */
internal class ConnectionDisplayChoice(val route: LocalDisplayRoute)

internal data class ConnectionView(
    val status: String = "USB connection is off.",
    val peer: ConnectionChoice? = null,
    val approval: ConnectionChoice? = null,
    val remembered: Boolean? = null,
    val active: Boolean = false,
    val reconnectAllowed: Boolean = true,
    val attempt: Any? = null,
    val retryPeer: ConnectionPeer? = null,
    val authenticated: Boolean = false,
    val cleanup: String? = null,
    val display: ConnectionDisplayChoice? = null,
    /** Original transition identity, including null-route cutoff; null is untouched. */
    val displaySelection: Any? = null,
    val cameraOffer: ConnectionCameraOfferChoice? = null,
    val camera: ConnectionCameraRouteChoice? = null,
    val microphoneOffer: ConnectionAudioOfferChoice? = null,
    val microphone: ConnectionAudioRouteChoice? = null,
    val speakersOffer: ConnectionAudioOfferChoice? = null,
    val speakers: ConnectionAudioRouteChoice? = null,
)

/** Portable transition owner. Storage stays behind the injected cutoff port;
 * authority is recorded before publishing a changed selection. No UI or native
 * work is performed here. Generation tokens never wrap or reuse identities. */
internal class ConnectionPresentation(private val cutOffDisplay: () -> Unit = {}) {
    private val mutable = MutableStateFlow(ConnectionView())
    val state = mutable.asStateFlow()
    private var generation: Any? = null
    private var accepting = false
    private var finished = true
    private var displayOwner = 0L
    private val camera = ConnectionCameraPresentation()
    private val microphone = ConnectionAudioPresentation(ConnectionManagement.Resource.MICROPHONE)
    private val speakers = ConnectionAudioPresentation(ConnectionManagement.Resource.SPEAKERS)

    @Synchronized fun begin(): Any {
        val token = Any()
        generation = token; accepting = true; finished = false; displayOwner = 0
        resetMedia()
        publish(ConnectionView(status = "Opening USB connection…", active = true, attempt = token,
            cleanup = mutable.value.cleanup))
        return token
    }

    @Synchronized fun event(token: Any, event: ConnectionWorkerEvent) {
        if (generation !== token || finished) return
        when (event) {
            is ConnectionWorkerEvent.Trust -> trust(event)
            is ConnectionWorkerEvent.Ended -> ended(token, event.failure)
            else -> if (accepting) live(event)
        }
    }

    private fun live(event: ConnectionWorkerEvent) {
        when (event) {
            is ConnectionWorkerEvent.Peer -> peer(event.ticket, event.local, event.remembered, false)
            is ConnectionWorkerEvent.Pairing -> peer(event.ticket, event.local, false, true)
            is ConnectionWorkerEvent.State -> phase(event.phase)
            is ConnectionWorkerEvent.Media -> media(event)
            else -> Unit
        }
    }
    private fun media(event: ConnectionWorkerEvent.Media) {
        when (event) {
            is ConnectionWorkerEvent.Display -> display(event.route)
            is ConnectionWorkerEvent.DisplayClosed -> displayClosed(event.lease)
            is ConnectionWorkerEvent.ConsentMedia -> if (event.lease.key.resource == ConnectionManagement.Resource.CAMERA) camera(event) else audio(event)
            else -> Unit
        }
    }
    private fun camera(event: ConnectionWorkerEvent.Media) {
        val state = mutable.value
        if (!state.authenticated) return
        val ticket = state.peer?.ticket
        when (event) {
            is ConnectionWorkerEvent.MediaOffered -> camera.offered(ticket, event.offer)
            is ConnectionWorkerEvent.MediaRouteReady -> camera.admitted(ticket, event.route)
            is ConnectionWorkerEvent.MediaClosed -> camera.closed(ticket, event.lease)
            else -> return
        }
        publish(state.copy(cameraOffer = camera.offer, camera = camera.route))
    }

    private fun resetMedia() { camera.reset(); microphone.reset(); speakers.reset() }
    private fun clearMedia() { camera.clear(); microphone.clear(); speakers.clear() }
    private fun publish(value: ConnectionView) {
        val selection = if (displayTransition(mutable.value, value)) {
            cutOffDisplay()
            Any()
        } else mutable.value.displaySelection
        mutable.value = value.copy(displaySelection = selection, retryPeer = rememberedPeer(value), microphoneOffer = microphone.offer, microphone = microphone.route,
            speakersOffer = speakers.offer, speakers = speakers.route)
    }
    private fun displayTransition(previous: ConnectionView, next: ConnectionView): Boolean =
        previous.attempt !== next.attempt || previous.active != next.active ||
            previous.reconnectAllowed != next.reconnectAllowed || previous.display !== next.display
    /** Durable same-attempt eligibility survives conflated authenticated/end
     * observations. A cached pin alone cannot produce it. */
    private fun rememberedPeer(value: ConnectionView): ConnectionPeer? = when {
        !value.reconnectAllowed || value.remembered != true -> null
        value.authenticated -> value.peer?.ticket?.peer
        else -> value.retryPeer?.takeIf { it == value.peer?.ticket?.peer }
    }
    private val audioPresentations = arrayOf<ConnectionAudioPresentation?>(null, null, microphone, speakers)
    private fun audioPresentation(resource: ConnectionManagement.Resource): ConnectionAudioPresentation? = audioPresentations[resource.ordinal]
    private fun audio(event: ConnectionWorkerEvent.ConsentMedia) {
        val state = mutable.value
        if (!state.authenticated) return
        val projection = audioPresentation(event.lease.key.resource) ?: return
        val ticket = state.peer?.ticket
        when (event) {
            is ConnectionWorkerEvent.MediaOffered -> projection.offered(ticket, event.offer)
            is ConnectionWorkerEvent.MediaRouteReady -> projection.admitted(ticket, event.route)
            is ConnectionWorkerEvent.MediaClosed -> projection.closed(ticket, event.lease)
        }
        publish(state)
    }

    private fun peer(ticket: ConnectionTicket, local: ConnectionPeer, remembered: Boolean, prompt: Boolean) {
        require(ticket.epoch > 0)
        val choice = ConnectionChoice(ticket, local)
        clearMedia()
        publish(mutable.value.copy(peer = choice, approval = if (prompt) choice else null,
            remembered = remembered, authenticated = false, display = null, cameraOffer = null, camera = null,
            status = if (prompt) "Compare fingerprints on both devices." else "Checking remembered computer…"))
    }

    private fun phase(phase: ConnectionWorkerPhase) {
        val text = when (phase) {
            ConnectionWorkerPhase.OPENING -> "Establishing secure USB connection…"
            ConnectionWorkerPhase.WAITING_APPROVAL -> "Waiting for pairing approval…"
            ConnectionWorkerPhase.AUTHENTICATED -> "USB connection authenticated."
            ConnectionWorkerPhase.CLOSING -> "Closing USB connection…"
        }
        val authenticated = phase == ConnectionWorkerPhase.AUTHENTICATED
        val closing = phase == ConnectionWorkerPhase.CLOSING
        if (closing) accepting = false
        mediaPhase(authenticated)
        publish(mutable.value.copy(status = text, authenticated = authenticated,
            approval = if (authenticated || closing) null else mutable.value.approval,
            active = !closing, display = if (authenticated) mutable.value.display else null,
            cameraOffer = camera.offer, camera = camera.route))
    }

    private fun mediaPhase(authenticated: Boolean) { if (!authenticated) clearMedia() }

    private fun display(route: LocalDisplayRoute) {
        val state = mutable.value
        if (!state.authenticated || state.peer?.ticket != route.lease.connection) return
        if (route.lease.owner <= displayOwner) return
        displayOwner = route.lease.owner
        publish(state.copy(display = ConnectionDisplayChoice(route)))
    }
    private fun displayClosed(lease: ConnectionResourceLease) {
        val state = mutable.value
        if (state.peer?.ticket != lease.connection) return
        displayOwner = maxOf(displayOwner, lease.owner)
        if (state.display?.route?.lease == lease) publish(state.copy(display = null))
    }

    private fun trust(event: ConnectionWorkerEvent.Trust) {
        if (mutable.value.peer?.ticket?.peer != event.peer) return
        publish(mutable.value.copy(remembered = event.remembered))
    }

    @Synchronized fun decide(token: Any, choice: ConnectionChoice, allow: Boolean, remember: Boolean): ConnectionWorkerCommand? {
        if (generation !== token || !accepting || mutable.value.approval !== choice) return null
        if (!allow) accepting = false
        publish(mutable.value.copy(approval = null, active = allow, reconnectAllowed = allow,
            status = if (allow) "Approval submitted; verifying connection…" else "Computer denied; closing connection…"))
        return ConnectionWorkerCommand.Decide(choice.ticket, allow, allow && remember)
    }

    @Synchronized fun revoke(token: Any, choice: ConnectionChoice): ConnectionWorkerCommand? {
        if (generation !== token || !accepting || mutable.value.peer !== choice) return null
        accepting = false
        clearMedia()
        publish(mutable.value.copy(approval = null, active = false, reconnectAllowed = false, authenticated = false, display = null, cameraOffer = null, camera = null,
            status = "Revoking computer; waiting for saved trust update…"))
        return ConnectionWorkerCommand.Revoke(choice.ticket.peer)
    }

    @Synchronized fun stop(token: Any) {
        if (generation !== token) return
        if (finished) {
            publish(mutable.value.copy(reconnectAllowed = false))
            return
        }
        accepting = false
        clearMedia()
        publish(mutable.value.copy(approval = null, active = false, reconnectAllowed = false, authenticated = false, display = null, cameraOffer = null, camera = null,
            status = "Disconnecting USB…", cleanup = "Closing USB resources…"))
    }

    @Synchronized fun ended(token: Any, failure: String?) {
        if (generation !== token || finished) return
        accepting = false
        clearMedia()
        publish(mutable.value.copy(approval = null, active = false, authenticated = false, display = null, cameraOffer = null, camera = null,
            status = failure ?: "USB connection ended.", cleanup = "Closing USB resources…"))
    }

    @Synchronized fun started(token: Any) {
        if (generation !== token || finished) return
        publish(mutable.value.copy(cleanup = null))
    }

    @Synchronized fun retired(token: Any) {
        if (generation !== token) return
        finished = true
        clearMedia()
        publish(mutable.value.copy(cleanup = null, display = null, authenticated = false, cameraOffer = null, camera = null))
    }
    @Synchronized fun cameraChoice(token: Any, choice: ConnectionCameraChoice, context: MediaLocalConsent): ConnectionWorkerCommand? {
        if (!cameraCurrent(token, choice)) return null
        return ConnectionWorkerCommand.MediaChoice(choice.lease, context)
    }
    @Synchronized fun cameraPermission(token: Any, choice: ConnectionCameraOfferChoice, granted: Boolean, context: MediaLocalConsent): ConnectionWorkerCommand? {
        if (!cameraCurrent(token, choice) || !choice.offer.permissionRequired) return null
        return ConnectionWorkerCommand.MediaPermission(choice.lease, granted, context)
    }
    private fun cameraCurrent(token: Any, choice: ConnectionCameraChoice): Boolean =
        generation === token && accepting && mutable.value.authenticated && camera.current(choice)

    @Synchronized fun audioChoice(token: Any, choice: ConnectionAudioChoice, context: MediaLocalConsent): ConnectionWorkerCommand? {
        if (!audioCurrent(token, choice)) return null
        return ConnectionWorkerCommand.MediaChoice(choice.lease, context)
    }
    @Synchronized fun audioPermission(token: Any, choice: ConnectionAudioOfferChoice, granted: Boolean, context: MediaLocalConsent): ConnectionWorkerCommand? {
        if (!audioCurrent(token, choice) || !choice.offer.permissionRequired) return null
        return ConnectionWorkerCommand.MediaPermission(choice.lease, granted, context)
    }
    private fun audioCurrent(token: Any, choice: ConnectionAudioChoice): Boolean =
        generation === token && accepting && mutable.value.authenticated && audioPresentation(choice.lease.key.resource)?.current(choice) == true

    @Synchronized fun cleanup(text: String) { publish(mutable.value.copy(cleanup = text))}
}
