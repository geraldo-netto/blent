package com.blent.connection

import com.blent.MediaLocalConsent

/** Focused portable ownership boundary. Closing is logical; retirement requires
 * every retained native participant's actual completion, including consumers. */
internal interface LocalResourceOwnership {
    val offer: ConnectionSessionEvent.Offered
    fun open(now: Long, factory: (Long) -> LocalEndpoint)
    fun advance(now: Long)
    fun admit(now: Long)
    fun stop(now: Long)
    fun retired(): Boolean
    fun quarantined(): Boolean
}
internal interface LocalDisplayProjection { fun route(): LocalDisplayRoute? }

/** Serialized exact-lease control. Publication records possible consumer exposure
 * BEFORE returning credentials. consumerRetired requires actual capture-worker
 * completion/no-start proof supplied by its retained native boundary adapter;
 * rejection, a timeout, socket EOF or sending cancellation is insufficient. */
internal interface LocalMediaProjection {
    fun offered(resource: ConnectionManagement.Resource): MediaOffer?
    fun mediaRoute(resource: ConnectionManagement.Resource): MediaRoute?
}
internal interface LocalMediaControl : LocalMediaProjection {
    fun pending(resource: ConnectionManagement.Resource): MediaPermissionRequest?
    fun choose(lease: ConnectionResourceLease, choice: MediaLocalConsent, now: Long): Boolean
    fun permissionResult(prompt: MediaPermissionRequest, granted: Boolean, choice: MediaLocalConsent, now: Long): Boolean
    fun consumerRetired(lease: ConnectionResourceLease, now: Long): Boolean
}

/** Current pending/admitted resource authority at the original runtime boundary.
 * Pure and bounded: expiry is checked before a late UI callback can open native
 * work, even when the protocol timer has not yet processed its closing event. */
internal interface ConnectionResourceAuthority {
    fun owns(lease: ConnectionResourceLease, now: Long): Boolean
}
