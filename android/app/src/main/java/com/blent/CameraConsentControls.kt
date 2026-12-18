package com.blent

import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.height
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp

@Composable
internal fun CameraConsentControls(access: MediaAccessControls<CameraAccessOffer>, view: MediaConsentView<CameraAccessOffer>, worker: MediaWorkerStatus?) {
    val offer = view.offer ?: return
    val lens = if (offer.lens == CameraLens.FRONT) "Front" else "Rear"
    val text = MediaConsentText(
        label = "camera",
        statusNoun = "USB camera",
        activity = "capture",
        request = "USB camera request: $lens.",
        advice = "Choose lens and profile on your computer. Pairing does not grant camera permission.",
        switchLabel = "Allow camera in background",
        switchDescription = "Allow camera in background",
        backgroundAdvice = "Background capture needs both your choice and the computer's request; it keeps camera service and CPU awake.",
        sharingAdvice = "Camera controls leave display sharing unchanged.",
        bottomSpace = 20.dp,
    )
    MediaConsentControls(access, view, text, worker) { Spacer(Modifier.height(8.dp)) }
}
