package com.blent

import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createComposeRule
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.LooperMode

/** T1667: tablet prompts follow the owner state; Settings revokes authorization. */
@RunWith(com.blent.ComposeFixtureRunner::class)
@Config(sdk = [34], qualifiers = "w960dp-h600dp-land", instrumentedPackages = ["androidx.compose.ui.platform"])
@LooperMode(LooperMode.Mode.PAUSED)
class NfcControlsTest {
    @get:Rule val compose = createComposeRule()
    private class Reader : NfcReaderPort {
        var active = false
        override fun availability() = NfcAvailability.ENABLED
        override fun enable(onTag: (NfcTagSource) -> Unit) { active = true }
        override fun disable() { active = false }
    }

    @Test fun t1667DialogsAskWaitSendAndReportOnce() {
        val app = RuntimeEnvironment.getApplication()
        app.getSharedPreferences("nfc", 0).edit().clear().commit()
        val preferences = NfcPreferences(app)
        val sent = mutableListOf<NfcStatus>()
        val deferred = mutableListOf<() -> Unit>()
        val owner = NfcReadOwner(preferences, { _, outcome -> sent += outcome.status; true },
            { _, _ -> {} }, { deferred += it }, { it() })
        val reader = Reader()
        owner.attach(reader)
        compose.setContent { BlentTheme { NfcReadDialog(owner); NfcSettings(owner, preferences) } }
        compose.onNodeWithContentDescription("Allow the computer to request NFC tag reads").assertIsOff()
        compose.runOnIdle { owner.offer(NfcEndpoint("ab".repeat(32), 4000, 30)) }
        compose.onNodeWithText("Allow NFC reading?").assertExists()
        compose.onNodeWithText("Allow").performClick()
        compose.onNodeWithText("Hold an NFC tag to the tablet").assertExists()
        compose.runOnIdle { assertTrue(preferences.allowed); assertTrue(reader.active) }
        compose.onNodeWithText("Cancel").performClick()
        compose.onNodeWithText("Sending to the computer…").assertExists()
        compose.runOnIdle { deferred.removeAt(0).invoke() }
        compose.onNodeWithText("Told the computer: cancelled.").assertExists()
        compose.onNodeWithText("OK").performClick()
        compose.onNodeWithText("NFC read").assertDoesNotExist()
        compose.runOnIdle { assertEquals(listOf(NfcStatus.CANCELLED), sent); assertFalse(reader.active) }
        compose.onNodeWithContentDescription("Allow the computer to request NFC tag reads").assertIsOn().performClick()
        compose.runOnIdle { assertFalse(preferences.allowed); owner.offer(NfcEndpoint("cd".repeat(32), 4000, 30)) }
        compose.onNodeWithText("Decline").performClick()
        compose.runOnIdle { deferred.removeAt(0).invoke(); assertEquals(NfcStatus.UNAUTHORIZED, sent.last()) }
        compose.onNodeWithContentDescription("Allow the computer to request NFC tag reads").performClick()
        compose.runOnIdle { assertTrue(NfcPreferences(app).allowed) }
    }
}
