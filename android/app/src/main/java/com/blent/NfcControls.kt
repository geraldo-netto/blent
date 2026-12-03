package com.blent

import android.content.Context
import android.os.Handler
import android.os.Looper
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import java.util.concurrent.Executors

/** Remembered tablet-wide permission for host-requested NFC reads. */
internal class NfcPreferences(context: Context) : NfcAuthorization {
    private val prefs = context.getSharedPreferences("nfc", Context.MODE_PRIVATE)
    val state = MutableStateFlow(prefs.getBoolean("allowed", false))
    override var allowed: Boolean
        get() = state.value
        set(value) { prefs.edit().putBoolean("allowed", value).apply(); state.value = value }
}

/** Process-wide owner: invitations survive Activity recreation; reader mode does not. */
internal object NfcOwner {
    private var owner: NfcReadOwner? = null
    private var preferences: NfcPreferences? = null
    fun get(context: Context): Pair<NfcReadOwner, NfcPreferences> {
        val existing = owner
        if (existing != null) return existing to checkNotNull(preferences)
        val app = context.applicationContext
        val stored = NfcPreferences(app)
        val handler = Handler(Looper.getMainLooper())
        val executor = Executors.newSingleThreadExecutor()
        val created = NfcReadOwner(stored, NfcSocketSender,
            { delay, action -> val run = Runnable(action); handler.postDelayed(run, delay); { handler.removeCallbacks(run) } },
            { executor.execute(it) }, { handler.post(it) })
        CoroutineScope(SupervisorJob() + Dispatchers.Main).launch {
            NfcInvitations.request.collect { request -> request?.let { NfcInvitations.request.value = null; created.offer(it) } }
        }
        owner = created
        preferences = stored
        return created to stored
    }
}

@Composable
internal fun NfcReadDialog(owner: NfcReadOwner) {
    when (val prompt = owner.prompt.collectAsState().value) {
        null -> Unit
        NfcPrompt.Authorize -> AlertDialog(onDismissRequest = owner::dismiss,
            title = { Text("Allow NFC reading?") },
            text = { Text("The connected computer asks this tablet to read NFC tags. Blent only reads tags; it never writes them or opens their contents. Your choice is remembered and can be changed in Settings.") },
            confirmButton = { Button(onClick = owner::allow) { Text("Allow") } },
            dismissButton = { OutlinedButton(onClick = owner::decline) { Text("Decline") } })
        is NfcPrompt.Waiting -> AlertDialog(onDismissRequest = owner::dismiss,
            title = { Text("Hold an NFC tag to the tablet") },
            text = { Text("The computer is waiting for one tag (up to ${prompt.seconds} seconds).") },
            confirmButton = { OutlinedButton(onClick = owner::cancel) { Text("Cancel") } })
        NfcPrompt.Sending -> AlertDialog(onDismissRequest = owner::dismiss,
            title = { Text("Sending to the computer…") }, text = {}, confirmButton = {})
        is NfcPrompt.Done -> AlertDialog(onDismissRequest = owner::dismiss,
            title = { Text("NFC read") }, text = { Text(prompt.message) },
            confirmButton = { Button(onClick = owner::dismiss) { Text("OK") } })
    }
}

@Composable
internal fun NfcSettings(owner: NfcReadOwner, preferences: NfcPreferences) {
    val allowed by preferences.state.collectAsState()
    SettingsSection("NFC tag reading")
    Row {
        Checkbox(allowed, { if (it) preferences.allowed = true else owner.revoke() },
            modifier = Modifier.semantics { contentDescription = "Allow the computer to request NFC tag reads" })
        Text("Allow the computer to request NFC tag reads")
    }
    Text("Each read starts from the computer and reads one tag while Blent is open. Blent never writes tags.",
        style = MaterialTheme.typography.bodySmall)
    Spacer(Modifier.height(20.dp))
}
