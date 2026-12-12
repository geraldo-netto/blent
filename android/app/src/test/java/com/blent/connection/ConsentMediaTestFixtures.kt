package com.blent.connection

import com.blent.AudioConsumerTarget
import com.blent.CameraCaptureTarget
import com.blent.connection.ConnectionManagement.Resource
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers

internal fun consentPresentation(resource: Resource) =
    ConnectionMediaPresentation(resource, ::ConsentMediaOfferChoice, ::ConsentMediaRouteChoice)

internal fun cameraConsumerSession(send: (ConnectionWorkerCommand) -> Boolean, dispatcher: CoroutineDispatcher) =
    ConnectionMediaConsumerSession(ConsentConsumerCommands(Resource.CAMERA), send, dispatcher) { route: MediaRoute, authority ->
        CameraCaptureTarget(ConnectionCameraTarget.endpoint(route), authority)
    }

internal fun audioConsumerSession(
    resource: Resource,
    send: (ConnectionWorkerCommand) -> Boolean,
    dispatcher: CoroutineDispatcher = Dispatchers.IO,
) = ConnectionMediaConsumerSession(ConsentConsumerCommands(resource), send, dispatcher) { route: MediaRoute, authority ->
    AudioConsumerTarget(ConnectionAudioTarget.endpoint(route), authority)
}

internal val ConnectionView.cameraOffer get() = media[Resource.CAMERA] as? ConsentMediaOfferChoice
internal val ConnectionView.camera get() = media[Resource.CAMERA] as? ConsentMediaRouteChoice
internal val ConnectionView.microphoneOffer get() = media[Resource.MICROPHONE] as? ConsentMediaOfferChoice
internal val ConnectionView.microphone get() = media[Resource.MICROPHONE] as? ConsentMediaRouteChoice
internal val ConnectionView.speakersOffer get() = media[Resource.SPEAKERS] as? ConsentMediaOfferChoice
internal val ConnectionView.speakers get() = media[Resource.SPEAKERS] as? ConsentMediaRouteChoice
