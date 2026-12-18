package com.blent

import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.key
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp

internal data class MediaConsentText(
    val label: String,
    val statusNoun: String,
    val activity: String,
    val request: String,
    val advice: String,
    val switchLabel: String,
    val switchDescription: String,
    val backgroundAdvice: String,
    val sharingAdvice: String,
    val bottomSpace: Dp,
)

@Composable
internal fun <O : MediaAccessOffer> MediaControls(
    access: MediaAccessControls<O>?,
    legacy: @Composable () -> Unit,
    consent: @Composable (MediaAccessControls<O>, MediaConsentView<O>) -> Unit,
) {
    val view = access?.state?.collectAsState()?.value
    if (access != null && view?.offer != null) consent(access, view) else legacy()
}

/** Captured Stop belongs only to the ADB run shown alongside the USB request. */
@Composable
internal fun AdbSessionControls(label: String, status: String, revision: Long?, stop: (Long) -> Unit) {
    if (revision == null) return
    key(revision) {
        SettingsSection("ADB $label")
        Text(status, style = MaterialTheme.typography.bodySmall)
        OutlinedButton(onClick = { stop(revision) }) { Text("Stop ADB $label") }
    }
}

/** One original owner keeps its control nodes across metadata publications.
 * Replacement owners get separate nodes, so retained actions cannot follow a
 * reused callback into new consent. The domain still validates each offer. */
@Composable
internal fun <O : MediaAccessOffer> MediaConsentControls(
    access: MediaAccessControls<O>,
    view: MediaConsentView<O>,
    text: MediaConsentText,
    worker: MediaWorkerStatus?,
    canStart: Boolean = true,
    startAllowedNow: () -> Boolean = { true },
    beforeButtons: @Composable () -> Unit,
) {
    val offer = view.offer ?: return
    key(MediaControlIdentity(offer.owner)) {
        Column {
            SettingsSection("${text.label.replaceFirstChar { it.uppercase() }} sharing")
            Text(text.request)
            Text(mediaConsentStatus(view, text), style = MaterialTheme.typography.bodySmall)
            UsbWorkerStatus(view, worker)
            Text(text.advice, style = MaterialTheme.typography.bodySmall)
            beforeButtons()
            MediaConsentButtons(text.label, !view.enabled && view.foreground && canStart, view.enabled,
                { if (startAllowedNow()) access.start(offer) }, { access.stop(offer) })
            Row(verticalAlignment = Alignment.CenterVertically) {
                Switch(checked = view.backgroundAllowed, onCheckedChange = { access.background(offer, it) },
                    enabled = offer.backgroundRequested,
                    modifier = Modifier.semantics { contentDescription = text.switchDescription })
                Text(text.switchLabel)
            }
            Text(text.backgroundAdvice, style = MaterialTheme.typography.bodySmall)
            Text(text.sharingAdvice, style = MaterialTheme.typography.bodySmall)
            Spacer(Modifier.height(text.bottomSpace))
        }
    }
}

@Composable
private fun UsbWorkerStatus(view: MediaConsentView<*>, worker: MediaWorkerStatus?) {
    val offer = view.offer ?: return
    if (!view.enabled || !offer.admitted) return
    val status = worker?.forOffer(offer) ?: return
    Text(status, style = MaterialTheme.typography.bodySmall)
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun MediaConsentButtons(
    label: String, startEnabled: Boolean, stopEnabled: Boolean, start: () -> Unit, stop: () -> Unit,
) {
    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        Button(onClick = start, enabled = startEnabled) { Text("Start $label") }
        OutlinedButton(onClick = stop, enabled = stopEnabled) { Text("Stop $label") }
    }
}

private fun mediaConsentStatus(view: MediaConsentView<*>, text: MediaConsentText): String = when {
    !view.enabled -> "${text.statusNoun} is off. Start locally to accept this request."
    view.offer?.permissionRequired == true -> "${text.statusNoun} requested; waiting for Android permission."
    view.offer?.admitted == true -> "${text.statusNoun} admitted; ${text.activity} follows local permission and lifecycle."
    else -> "${text.statusNoun} requested; waiting for admission."
}
