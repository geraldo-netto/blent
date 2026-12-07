package com.blent.connection

import android.content.Context
import android.os.Handler
import android.os.Looper
import com.blent.NfcEndpoint
import com.blent.NfcOwner

/** Same-app main thread owns the Activity NFC API and prompt. Posted intents
 * retain the endpoint identity, and a withdrawn endpoint denies late admission. */
internal class AndroidNfcInvitationPort(private val context: () -> Context) : ConnectionNfcPort {
    private val handler = Handler(Looper.getMainLooper())
    override fun offer(endpoint: NfcEndpoint) {
        check(handler.post { NfcOwner.get(context()).first.offer(endpoint) })
    }
    override fun withdraw(endpoint: NfcEndpoint) {
        check(handler.post { NfcOwner.get(context()).first.withdraw(endpoint) })
    }
}
