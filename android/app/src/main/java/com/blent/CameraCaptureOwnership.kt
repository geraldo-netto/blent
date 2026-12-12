package com.blent

/** Explicit target takes precedence; retained ADB invitations remain available for local selection. */
internal class CameraCaptureSource {
    private var invitation: CameraEndpoint? = null
    var startOnSelection = true; private set
    var target: CameraCaptureTarget? = null; private set
    val endpoint: CameraEndpoint? get() = target?.endpoint ?: invitation
    fun invitation(value: CameraEndpoint?): Boolean {
        if (invitation == value) return false
        invitation = value
        if (target == null) startOnSelection = true
        return target == null
    }
    fun target(value: CameraCaptureTarget?): Boolean {
        if (target === value) return false
        target = value
        startOnSelection = value != null
        return true
    }
}
