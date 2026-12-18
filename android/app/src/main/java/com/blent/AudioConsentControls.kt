package com.blent

import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.ui.unit.dp

/** Persisted settings never grant fresh Start/background consent. */
@Composable
internal fun AudioConsentControls(binding: AudioBinding, access: MediaAccessControls<AudioAccessOffer>, view: MediaConsentView<AudioAccessOffer>) {
    val offer = view.offer ?: return
    val state by binding.state.collectAsState()
    val canStart = !offer.backgroundRequested || state.preferences.background
    val label = binding.label
    val text = MediaConsentText(
        label = label,
        statusNoun = "USB audio",
        activity = "playback/capture",
        request = "USB $label request.",
        advice = "Pairing does not grant audio access. Changing tablet settings stops the session.",
        switchLabel = "Allow this request in background",
        switchDescription = "Allow this $label request in background",
        backgroundAdvice = "Background sharing needs both your choice and the computer's request; it keeps audio service and CPU awake.",
        sharingAdvice = "Audio controls leave display and camera sharing unchanged.",
        bottomSpace = 8.dp,
    )
    MediaConsentControls(access, view, text, state.usbWorker, canStart, { !offer.backgroundRequested || binding.preferences.background }) {
        if (!canStart) Text("This request needs background $label. Enable the background setting below first.",
            style = MaterialTheme.typography.bodySmall)
    }
}
