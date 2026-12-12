package com.blent

internal fun cameraActivityOwner(
    binding: CameraBinding,
    consent: MediaConsentPolicy<CameraAccessOffer>,
    prompts: LocalPermissionPrompts,
) = MediaActivityOwner("Camera", prompts, binding::permissionPending, binding::permissionResult,
    start = { binding.permissionChanged(); consent.foreground(true); binding.start() },
    stop = { consent.foreground(false); binding.stop() },
    retire = { prompts.clear(); consent.clear(); binding.shutdown() },
)
