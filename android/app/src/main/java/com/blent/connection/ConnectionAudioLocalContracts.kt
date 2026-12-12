package com.blent.connection

internal fun requireAudioResource(resource: ConnectionManagement.Resource) {
    require(resource == ConnectionManagement.Resource.MICROPHONE || resource == ConnectionManagement.Resource.SPEAKERS)
}
