package com.blent.connection

import com.blent.MediaLocalConsent

/** Opaque local identity. A decoded lease or grant callback cannot recreate it. */
internal class AudioPermissionRequest(val lease: ConnectionResourceLease) {
    init { ConnectionLocalLease.validate(lease, ConnectionManagement.Resource.MICROPHONE) }
}
internal fun requireAudioResource(resource: ConnectionManagement.Resource) {
    require(resource == ConnectionManagement.Resource.MICROPHONE || resource == ConnectionManagement.Resource.SPEAKERS)
}
/** Exact original lease controls. Closing/rejection cannot substitute for actual
 * endpoint and external audio worker completion. Methods are prompt/nonblocking. */
internal interface LocalAudioProjection {
    fun audioOffered(resource: ConnectionManagement.Resource): MediaOffer?
    fun audio(resource: ConnectionManagement.Resource): MediaRoute?
}
internal interface LocalAudioControl : LocalAudioProjection {
    fun chooseAudio(lease: ConnectionResourceLease, choice: MediaLocalConsent, now: Long): Boolean
    fun audioConsumerRetired(lease: ConnectionResourceLease, now: Long): Boolean
}
/** Optional original microphone permission boundary, separate from playback. */
internal interface LocalAudioPermissionControl {
    fun pendingAudio(): AudioPermissionRequest?
    fun audioPermissionResult(prompt: AudioPermissionRequest, granted: Boolean, choice: MediaLocalConsent, now: Long): Boolean
}
