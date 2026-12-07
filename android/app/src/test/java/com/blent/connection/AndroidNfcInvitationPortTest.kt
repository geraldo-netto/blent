package com.blent.connection

import android.os.Looper
import com.blent.*
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [27, 34])
class AndroidNfcInvitationPortTest {
    @Test fun t2022RealAppAdapterPublishesAndWithdrawsOnMainLooper() {
        val app = RuntimeEnvironment.getApplication()
        val (owner, preferences) = NfcOwner.get(app)
        val port = AndroidNfcInvitationPort { app }
        val endpoint = NfcEndpoint("a".repeat(64), 10000, 30, usb = true)
        preferences.allowed = false
        owner.attach(object : NfcReaderPort {
            override fun availability() = NfcAvailability.ENABLED
            override fun enable(onTag: (NfcTagSource) -> Unit) { error("No NFC consent yet") }
            override fun disable() = Unit
        })
        try {
            port.offer(endpoint)
            shadowOf(Looper.getMainLooper()).idle()
            assertSame(NfcPrompt.Authorize, owner.prompt.value)
            port.withdraw(endpoint)
            shadowOf(Looper.getMainLooper()).idle()
            assertNull(owner.prompt.value)
            assertTrue(endpoint.lifetime.retired())
        } finally { owner.withdraw(endpoint); owner.detach() }
    }
}
