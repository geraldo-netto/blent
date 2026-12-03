package com.blent

import android.app.Activity
import android.nfc.NfcAdapter
import android.nfc.Tag
import android.os.Bundle
import android.os.Looper
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowNfcAdapter

/** T1667: native adapter capability, reader registration and invitation ownership. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class NfcPlatformTest {
    @Test fun t1667AdapterReportsActualCapabilityAndOwnsReaderMode() {
        val activity = Robolectric.buildActivity(Activity::class.java).setup().get()
        ShadowNfcAdapter.setNfcHardwareExists(false)
        val missing = AndroidNfcReader(activity)
        assertEquals(NfcAvailability.UNSUPPORTED, missing.availability())
        missing.disable()
        ShadowNfcAdapter.setNfcHardwareExists(true)
        shadowOf(activity.packageManager).setSystemFeature(android.content.pm.PackageManager.FEATURE_NFC, true)
        val adapter = checkNotNull(NfcAdapter.getDefaultAdapter(activity))
        val reader = AndroidNfcReader(activity)
        shadowOf(adapter).setEnabled(false)
        assertEquals(NfcAvailability.DISABLED, reader.availability())
        shadowOf(adapter).setEnabled(true)
        assertEquals(NfcAvailability.ENABLED, reader.availability())
        val discovered = mutableListOf<NfcTagSource>()
        reader.enable { discovered += it }
        assertTrue(shadowOf(adapter).isInReaderMode)
        shadowOf(adapter).dispatchTagDiscovered(ShadowNfcAdapter.createMockTag())
        assertEquals(1, discovered.size)
        assertEquals(NfcStatus.NOT_NDEF, discovered.single().read().status)
        reader.disable()
        assertFalse("T1667 reader mode was not retired", shadowOf(adapter).isInReaderMode)
    }

    private fun mockTag(tech: Int, extras: Bundle): Tag {
        val create = Tag::class.java.methods.first { it.name == "createMockTag" }
        val base = arrayOf<Any>(byteArrayOf(1, 2, 3, 4), intArrayOf(tech), arrayOf(extras))
        val arguments = if (create.parameterCount == 4) base + 0L else base
        return create.invoke(null, *arguments) as Tag
    }

    @Test fun t1667UnreadableNdefTagNeverLeaksData() {
        val extras = Bundle().apply {
            putParcelable("ndefmsg", null); putInt("ndefmaxlength", 128); putInt("ndefcardstate", 1); putInt("ndeftype", 2)
        }
        val tag = AndroidNfcTag(mockTag(6, extras))
        tag.run()
        val outcome = tag.read()
        assertTrue("T1667 unreadable tag produced data", outcome is NfcOutcome.Refused)
        shadowOf(Looper.getMainLooper()).idle()
    }

    @Test fun t1667ProcessOwnerReusesOnePreferenceAndConsumesInvitations() {
        val app = RuntimeEnvironment.getApplication()
        val (owner, preferences) = NfcOwner.get(app)
        assertSame(owner, NfcOwner.get(app).first)
        assertSame(preferences, NfcOwner.get(app).second)
        var disabled = 0
        owner.attach(object : NfcReaderPort {
            override fun availability() = NfcAvailability.ENABLED
            override fun enable(onTag: (NfcTagSource) -> Unit) {}
            override fun disable() { disabled++ }
        })
        preferences.allowed = true
        val closed = java.net.ServerSocket(0).use { it.localPort }
        NfcInvitations.request.value = NfcEndpoint("ab".repeat(32), closed, 30)
        shadowOf(Looper.getMainLooper()).idle()
        assertNull("T1667 invitation was not consumed", NfcInvitations.request.value)
        assertTrue(owner.prompt.value is NfcPrompt.Waiting)
        owner.cancel()
        shadowOf(Looper.getMainLooper()).idle()
        assertEquals("T1667 reader retired off the main thread", 1, disabled)
        owner.detach()
        preferences.allowed = false
    }
}
