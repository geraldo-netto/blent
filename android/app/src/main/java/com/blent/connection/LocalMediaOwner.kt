package com.blent.connection

import com.blent.MediaLocalConsent
import com.blent.connection.ConnectionManagement.Resource

/** Owns consent and native retirement for one exact camera, microphone or speaker lease.
 * Camera observes its default choice immediately. Audio waits for the first local choice. */
internal class LocalMediaOwner(
    override val offer: ConnectionSessionEvent.Offered,
    private val endpoints: ConnectionEndpoints,
    block: Int,
    private val limits: ConnectionRunLimits,
    authority: ConnectionResourceAuthority,
) : LocalResourceOwnership,
    LocalResourcePermit, ConnectionMediaConsentAuthority, ConnectionDeadlineSource {
    private var previous = 0L
    private var selected = offer.lease.key.resource == Resource.CAMERA
    private var publication = offer.mediaOffer()
    private var choice = MediaLocalConsent(
        foreground = false,
        permission = offer.lease.key.resource == Resource.SPEAKERS,
        enabled = selected,
        backgroundAllowed = false,
    )
    private val consent = publication.consent(this)
    private val native = LocalMediaResource(offer, endpoints, block, limits, authority, this, { consent.stop() })

    private fun time(now: Long) {
        require(now >= previous && now <= Long.MAX_VALUE - maxOf(limits.ioTimeoutMs, limits.retirementTimeoutMs))
        previous = now
    }
    override fun owns(lease: ConnectionResourceLease): Boolean = native.owns(lease, previous)
    override fun admitted(lease: ConnectionResourceLease): Boolean = native.admitted(lease, previous)
    override fun opening(lease: ConnectionResourceLease): Boolean = consent.preparationAllowed(lease, choice)
    override fun admission(lease: ConnectionResourceLease): Boolean = consent.captureAllowed(lease, choice)
    override fun open(now: Long, factory: (Long) -> LocalEndpoint) {
        time(now)
        native.open(now, factory)
    }
    override fun advance(now: Long) {
        time(now)
        if (native.active()) update(now)
        native.advance(now)
    }
    private fun update(now: Long) {
        if (selected) apply(consent.update(choice), now)
        else if (!owns(offer.lease)) apply(consent.connectionLost(), now)
    }
    fun offered(): MediaOffer? {
        if (!owns(offer.lease) || endpoints.current(offer.lease)) return null
        val needed = consent.pending() != null
        if (publication.permissionRequired != needed) publication = publication.copy(permissionRequired = needed)
        return publication
    }
    fun route(): MediaRoute? = native.project(previous) { it.mediaRoute() }
    fun choose(lease: ConnectionResourceLease, choice: MediaLocalConsent, now: Long): Boolean {
        time(now)
        if (!owns(lease)) return false
        selected = true
        this.choice = choice
        apply(consent.update(choice), now)
        native.release()
        return true
    }
    fun pending(): MediaPermissionRequest? = if (owns(offer.lease)) consent.pending() else null
    fun permissionResult(prompt: MediaPermissionRequest, granted: Boolean, choice: MediaLocalConsent, now: Long): Boolean {
        time(now)
        if (!owns(prompt.lease) || consent.pending() !== prompt) return false
        this.choice = choice
        apply(consent.permissionResult(prompt, granted, choice), now)
        native.release()
        return true
    }
    private fun apply(action: ConnectionMediaConsentAction<MediaPermissionRequest>?, now: Long) {
        when (action) {
            null -> Unit
            is ConnectionMediaConsentAction.Permission -> endpoints.permissionRequired(action.request.lease, now)
            ConnectionMediaConsentAction.Prepare -> native.prepare(now)
            is ConnectionMediaConsentAction.Reject -> {
                native.close(now)
                endpoints.reject(offer.lease, action.outcome)
            }
            is ConnectionMediaConsentAction.Cancel -> {
                native.close(now)
                endpoints.cancel(offer.lease, action.reason)
            }
        }
    }
    override fun admit(now: Long) {
        time(now)
        native.admit(now)
    }
    override fun stop(now: Long) {
        time(now)
        native.stop(now)
    }
    fun consumerRetired(lease: ConnectionResourceLease, now: Long): Boolean {
        time(now)
        return native.consumerRetired(lease, now)
    }
    override fun retired(): Boolean = native.retired()
    override fun quarantined(): Boolean = native.quarantined()
    override fun nextDeadline(): ConnectionDeadline = native.nextDeadline()
}
