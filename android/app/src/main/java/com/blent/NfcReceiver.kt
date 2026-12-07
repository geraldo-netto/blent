package com.blent

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import kotlinx.coroutines.flow.MutableStateFlow

/** T1667: one host-invited NFC read. The credential is session-only and never logged. */
internal class NfcEndpoint(
    val token: String, val port: Int, val waitSeconds: Int,
    val usb: Boolean = false, settled: () -> Unit = {},
) {
    val lifetime = NfcRequestLifetime(settled)
    fun valid(): Boolean = NFC_TOKEN.matches(token) && port in 1..65535 && waitSeconds in NfcWire.MIN_WAIT_SECONDS..NfcWire.MAX_WAIT_SECONDS
    override fun toString() = "NfcEndpoint(port=$port, waitSeconds=$waitSeconds)"
}

private val NFC_TOKEN = Regex("[0-9a-f]{64}")

internal object NfcEndpointIntent {
    fun read(intent: Intent): NfcEndpoint? = NfcEndpoint(intent.getStringExtra("token") ?: "",
        intent.getIntExtra("port", 0), intent.getIntExtra("wait_seconds", 0)).takeIf { it.valid() }
}

internal object NfcInvitations {
    val request = MutableStateFlow<NfcEndpoint?>(null)
}

/** Shell-only (DUMP permission) invitation from the host's owned ADB mapping. */
class NfcReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val endpoint = NfcEndpointIntent.read(intent) ?: return
        NfcInvitations.request.value = endpoint
        resultCode = 1
    }
}
