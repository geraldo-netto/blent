package com.blent.connection

import com.blent.NfcEndpoint

/** Main-process handoff. The caller serializes the original route with worker
 * events. Native NFC work can retire from another thread through the callback. */
internal interface ConnectionNfcPort {
    fun offer(endpoint: NfcEndpoint)
    fun withdraw(endpoint: NfcEndpoint)
}

internal class ConnectionNfcRelay(
    private val port: ConnectionNfcPort?,
    private val settled: () -> Unit,
) {
    private class Original(val lease: ConnectionResourceLease, val endpoint: NfcEndpoint, val port: ConnectionNfcPort?) {
        var closing = false
    }
    private var original: Original? = null

    @OptIn(ExperimentalStdlibApi::class)
    fun admit(route: LocalNfcRoute, visible: Boolean) {
        check(original == null) { "Original USB NFC invitation is still owned" }
        val endpoint = NfcEndpoint(route.credential.bytes().toHexString(), route.port,
            route.profile.waitSeconds, usb = true, settled = settled)
        val selected = port.takeIf { visible }
        original = Original(route.lease, endpoint, selected)
        selected?.offer(endpoint)
    }

    fun close(lease: ConnectionResourceLease? = null) {
        val held = original ?: return
        if (held.closing || (lease != null && lease != held.lease)) return
        held.closing = true
        held.endpoint.lifetime.close()
        held.port?.withdraw(held.endpoint)
    }

    fun takeRetired(): ConnectionResourceLease? {
        val held = original ?: return null
        if (!held.closing || !held.endpoint.lifetime.retired()) return null
        original = null
        return held.lease
    }

    fun retired(): Boolean = original == null
}
