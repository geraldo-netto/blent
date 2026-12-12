package com.blent.connection

import com.blent.*

/** Camera metadata and command boundary around shared original publication ownership. */
internal class ConnectionCameraAccess(private val binding: ConnectionBinding) {
    private val access = ConnectionMediaAccess<ConsentMediaChoice, CameraAccessOffer, CameraEndpoint, CameraCaptureTarget>(
        binding, { it.media[ConnectionManagement.Resource.CAMERA] }, binding.cameraTarget,
        { (it as? ConsentMediaRouteChoice)?.route?.let(ConnectionCameraTarget::endpoint) },
        ::offer, binding::mediaChoice, binding::mediaPermission,
    )
    val offers = access.offers
    val captures = access.captures
    fun capture() = access.capture()
    fun project(view: ConnectionView = binding.state.value) = access.project(view)
    private fun offer(owner: Any, choice: ConsentMediaChoice, authority: MediaAccessAuthority): CameraAccessOffer {
        val profile = choice.profile as ConnectionManagement.Camera
        return CameraAccessOffer(owner, CameraLens.entries.first { it.wire == profile.lens }, profile.background,
            (choice as? ConsentMediaOfferChoice)?.offer?.permissionRequired == true,
            choice is ConsentMediaRouteChoice, authority)
    }
}
