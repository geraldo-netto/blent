package com.blent.connection

import com.blent.*

/** Independent audio metadata and original permission boundary. Speaker offers
 * never enter microphone SDK policy. Native capability is composed separately. */
internal class ConnectionAudioAccess(private val binding: ConnectionBinding, private val resource: ConnectionManagement.Resource) {
    private val direction = audioDirection(resource)
    private val access = ConnectionMediaAccess<ConsentMediaChoice, AudioAccessOffer, AudioEndpoint, AudioConsumerTarget>(
        binding, { it.media[resource] }, if (resource == ConnectionManagement.Resource.MICROPHONE) binding.microphoneTarget else binding.speakersTarget,
        { (it as? ConsentMediaRouteChoice)?.route?.let(ConnectionAudioTarget::endpoint) },
        ::offer, binding::mediaChoice, binding::mediaPermission,
    )
    val offers = access.offers
    val captures = access.captures
    fun capture() = access.capture()
    fun project(view: ConnectionView = binding.state.value) = access.project(view)
    private fun offer(owner: Any, choice: ConsentMediaChoice, authority: MediaAccessAuthority): AudioAccessOffer {
        val profile = choice.profile as ConnectionManagement.Audio
        return AudioAccessOffer(owner, direction,
            profile.background, (choice as? ConsentMediaOfferChoice)?.offer?.permissionRequired == true,
            choice is ConsentMediaRouteChoice, authority)
    }
}
