package com.blent.connection

import com.blent.AudioEndpoint

/** Typed audio boundary. Playback/capture sees validated endpoint settings and
 * exact consumer authority; wire/worker implementation stays in this adapter. */
internal object ConnectionAudioTarget {
    fun endpoint(route: MediaRoute): AudioEndpoint {
        val token = route.credential.bytes().toHexString()
        val direction = audioDirection(route.lease.key.resource)
        val profile = route.profile as ConnectionManagement.Audio
        return AudioEndpoint(token, route.port, direction, profile.processing, profile.bufferMs, profile.background)
    }
}
