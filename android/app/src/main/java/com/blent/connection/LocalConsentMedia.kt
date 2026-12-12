package com.blent.connection

import com.blent.connection.ConnectionManagement.Resource

internal object ConsentMediaLease {
    val resources = listOf(Resource.CAMERA, Resource.MICROPHONE, Resource.SPEAKERS)
    fun validate(lease: ConnectionResourceLease) {
        require(lease.key.resource in resources)
        ConnectionLocalLease.validate(lease, lease.key.resource)
    }
    fun prompting(lease: ConnectionResourceLease) {
        validate(lease)
        require(lease.key.resource != Resource.SPEAKERS)
    }
    fun profile(lease: ConnectionResourceLease, value: ConnectionManagement.MediaProfile) {
        validate(lease)
        ConnectionManagement.encode(ConnectionManagement.Offer(lease.key, ConnectionManagement.Credential(ByteArray(32)), value))
    }
}
internal data class MediaOffer(
    override val lease: ConnectionResourceLease, override val profile: ConnectionManagement.MediaProfile,
    val permissionRequired: Boolean = false,
) : LocalMediaOffer<ConnectionManagement.MediaProfile> {
    init {
        ConsentMediaLease.profile(lease, profile)
        if (permissionRequired) ConsentMediaLease.prompting(lease)
    }
}
internal data class MediaRoute(
    override val lease: ConnectionResourceLease, override val credential: ConnectionManagement.Credential,
    override val port: Int, override val profile: ConnectionManagement.MediaProfile,
) : LocalMediaRoute<ConnectionManagement.MediaProfile> {
    init { require(port in 1..65535); ConsentMediaLease.profile(lease, profile) }
}

/** Choices bind UI callbacks to the exact original publication. */
internal sealed interface ConsentMediaChoice : ConnectionMediaChoice {
    val profile: ConnectionManagement.MediaProfile
}

internal class ConsentMediaOfferChoice(val offer: MediaOffer) : ConsentMediaChoice {
    override val lease get() = offer.lease
    override val profile get() = offer.profile
}

internal class ConsentMediaRouteChoice(val route: MediaRoute) : ConsentMediaChoice {
    override val lease get() = route.lease
    override val profile get() = route.profile
}

/** A reply must identify the original prompt object as well as its lease. */
internal class MediaPermissionRequest(val lease: ConnectionResourceLease) {
    init { ConsentMediaLease.prompting(lease) }
}

internal fun ConnectionSessionEvent.Offered.mediaOffer(): MediaOffer {
    val profile = profile as? ConnectionManagement.MediaProfile
        ?: throw IllegalArgumentException("Expected a camera or audio profile")
    return MediaOffer(lease, profile)
}

internal fun MediaOffer.consent(authority: ConnectionMediaConsentAuthority) =
    ConnectionMediaConsent(lease, profile.background, lease.key.resource != Resource.SPEAKERS,
        authority, ::MediaPermissionRequest)
