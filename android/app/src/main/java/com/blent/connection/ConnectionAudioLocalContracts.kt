package com.blent.connection

internal fun audioDirection(resource: ConnectionManagement.Resource): Int = when (resource) {
    ConnectionManagement.Resource.MICROPHONE -> 1
    ConnectionManagement.Resource.SPEAKERS -> 2
    else -> throw IllegalArgumentException("Expected an audio resource")
}

internal fun requireAudioResource(resource: ConnectionManagement.Resource) {
    audioDirection(resource)
}
