package com.blent

import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.semantics.SemanticsActions
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.*
import org.robolectric.annotation.Config
import org.robolectric.annotation.LooperMode

@RunWith(com.blent.ComposeFixtureRunner::class)
@Config(sdk = [27, 34], qualifiers = "w960dp-h600dp-land", instrumentedPackages = ["androidx.compose.ui.platform"])
@LooperMode(LooperMode.Mode.PAUSED)
class AudioControlsTest {
    @get:Rule val compose = createComposeRule()
    @Test fun t718_settingsArePassiveAndStopIsIndependent() {
        checkControls(1)
    }
    @Test fun t719_speakerSettingsArePassiveAndVolumeBounded() {
        checkControls(2)
    }
    private fun checkControls(direction: Int) {
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
        val invitations = MutableStateFlow<AudioEndpoint?>(null)
        var opened = 0; var permission = false
        val context = RuntimeEnvironment.getApplication()
        val binding = AudioBinding(AudioPreferencesStore.load(context, direction), {}, { permission },
            { _, _, _ -> object : LifecycleRun {
                override suspend fun execute() { opened++; awaitCancellation() }
                override fun cancel() {}
                override suspend fun retire() {}
            } }, invitations, scope, {}, direction, { AudioPreferencesStore.save(it, context, direction) })
        val label = binding.label
        val gain = if (direction == 1) 150 else 75
        binding.start()
        compose.setContent { BlentTheme { SettingsSheet(SettingsValues(), null, {}, false, {}, onSettingsEvent = {}, cameraControls = { AudioControls(binding) }) } }
        try {
            if (direction == 1) compose.onNodeWithText("Sharing notifications").performScrollTo().assertExists()
            compose.onNodeWithText("Allow $label").performScrollTo().assertIsNotEnabled()
            compose.onNodeWithText("Raw").performScrollTo().performClick()
            compose.runOnIdle { assertEquals(2, binding.preferences.processing); assertEquals(0, opened) }
            compose.onNodeWithText("Speech").performScrollTo().performClick()
            compose.onNodeWithText("Use host setting").performScrollTo().performClick()
            compose.onNodeWithContentDescription("Use built-in $label").performScrollTo().performClick()
            compose.onNodeWithContentDescription("Allow background $label").performScrollTo().performClick()
            if (direction == 2) {
                compose.onNodeWithContentDescription("Request low-latency speaker mode").performScrollTo().performClick()
                compose.runOnIdle {
                    assertTrue(binding.preferences.speakerLowLatency)
                    assertTrue(AudioPreferencesStore.load(RuntimeEnvironment.getApplication(), 2).speakerLowLatency)
                    assertFalse(AudioPreferencesStore.load(RuntimeEnvironment.getApplication(), 1).speakerLowLatency)
                }
            } else compose.onNodeWithContentDescription("Request low-latency speaker mode").assertDoesNotExist()
            compose.onAllNodes(SemanticsMatcher.keyIsDefined(SemanticsActions.SetProgress)).onLast().performScrollTo().performSemanticsAction(SemanticsActions.SetProgress) { it(gain.toFloat()) }
            compose.runOnIdle { assertEquals(gain, binding.preferences.gain); assertEquals(0, opened)
                invitations.value = AudioEndpoint("a".repeat(64), 12345, direction, 1, 40, false); permission = true }
            compose.onNodeWithText("Allow $label").performScrollTo().performClick()
            compose.runOnIdle { assertEquals(1, opened) }
            compose.onNodeWithText("Stop $label").performScrollTo().performClick()
            compose.runOnIdle { assertFalse(binding.sharing) }
        } finally { compose.runOnIdle { binding.shutdown(); scope.cancel() } }
    }
}
