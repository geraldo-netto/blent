package com.blent

import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.annotation.Config
import org.robolectric.annotation.LooperMode

@RunWith(ComposeFixtureRunner::class)
@Config(sdk = [27, 34], qualifiers = "w960dp-h600dp-land", instrumentedPackages = ["androidx.compose.ui.platform"])
@LooperMode(LooperMode.Mode.PAUSED)
class UsbWorkerConsentStatusTest {
    @get:Rule val compose = createComposeRule()

    private class Allowed(private val acceptsStop: Boolean = true) : MediaAccessAuthority, MediaConsumerAuthority {
        var stopRequests = 0
            private set
        override fun current() = true
        override fun update(context: MediaLocalConsent) = true
        override fun permissionResult(granted: Boolean, context: MediaLocalConsent) = granted
        override fun retain(): MediaConsumerClaim = object : MediaConsumerClaim {
            override fun current() = true
            override fun retired(proof: ResourceRetirement) {}
        }
        override fun stop(): Boolean {
            stopRequests++
            return acceptsStop
        }
    }

    private class Worker(val report: (String) -> Unit) : LifecycleRun {
        val finished = CompletableDeferred<Exception?>()
        override suspend fun execute() { finished.await()?.let { throw it } }
        override fun cancel() { finished.complete(null) }
        override suspend fun retire() {}
    }

    @Test fun t2393AudioShowsOnlyTheAdmittedOriginalWorkersOutcome() {
        verifyAudioStatus(stopLocally = false)
    }

    @Test fun t2393AudioClearsPlayingStatusWhenTheOriginalStopIsUnacknowledged() {
        verifyAudioStatus(stopLocally = true)
    }

    private fun verifyAudioStatus(stopLocally: Boolean) {
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
        val workers = mutableListOf<Worker>()
        val audio = AudioBinding(AudioPreferences(), {}, { true }, { _, _, report ->
            Worker(report).also(workers::add)
        }, MutableStateFlow(null), scope, {}, 2, {})
        val endpoint = AudioEndpoint("a".repeat(64), 12345, 2, 1, 40, false)
        val policy = MediaConsentPolicy<AudioAccessOffer>({ true }, LocalPermissionPrompts())
        policy.foreground(true)
        val selection = MediaConsumerSelection({ policy.state.value }, { true }, ::AudioConsumerTarget)
        val original = listOf("same host metadata")
        val originalAuthority = Allowed(acceptsStop = !stopLocally)
        try {
            audio.start()
            admitAudio(audio, selection, policy, endpoint, original, originalAuthority)
            compose.setContent { BlentTheme { AudioControls(audio, policy) } }
            compose.onNodeWithText("USB audio admitted; playback/capture follows local permission and lifecycle.").assertExists()
            compose.runOnIdle { workers.single().report("Speaker playback paused by fixture") }
            compose.onNodeWithText("Speaker playback paused by fixture").assertExists()
            if (stopLocally) {
                compose.runOnIdle {
                    audio.stopSharing()
                    assertFalse(audio.sharing)
                    assertEquals(1, originalAuthority.stopRequests)
                }
                compose.onNodeWithText("USB audio admitted; playback/capture follows local permission and lifecycle.").assertExists()
                compose.onNodeWithText("Speaker playback paused by fixture").assertDoesNotExist()
                compose.onNodeWithText("Worker stop requested.").assertExists()
                return
            }
            val replacement = original.toMutableList()
            compose.runOnIdle {
                val authority = Allowed()
                val offer = AudioAccessOffer(replacement, 2, false, false, true, authority)
                policy.observe(offer)
                assertTrue(policy.start(offer))
            }
            compose.onNodeWithText("Speaker playback paused by fixture").assertDoesNotExist()
            compose.runOnIdle {
                admitAudio(audio, selection, policy, endpoint, replacement)
                workers.first().report("Stale speaker status")
                workers.last().finished.complete(IllegalStateException("Current speaker failed"))
            }
            compose.onNodeWithText("Stale speaker status").assertDoesNotExist()
            compose.onNodeWithText("Current speaker failed").assertExists()
            compose.runOnIdle { audio.stopSharing() }
            compose.onNodeWithText("Current speaker failed").assertExists()
        } finally { audio.shutdown(); scope.cancel() }
    }

    private fun admitAudio(audio: AudioBinding,
        selection: MediaConsumerSelection<AudioAccessOffer, AudioEndpoint, AudioConsumerTarget>,
        policy: MediaConsentPolicy<AudioAccessOffer>, endpoint: AudioEndpoint, owner: Any, authority: Allowed = Allowed()) {
        val offer = AudioAccessOffer(owner, 2, false, false, true, authority)
        policy.observe(offer)
        assertTrue(policy.start(offer))
        audio.useTarget(checkNotNull(selection.project(MediaConsumerPublication(owner, AudioConsumerTarget(endpoint, authority)))))
    }

    @Test fun t2393CameraShowsCaptureStatusAndTerminalFailureBesideConsent() {
        verifyCameraStatus(stopLocally = false)
    }

    @Test fun t2393CameraClearsCapturingStatusWhenTheOriginalStopIsUnacknowledged() {
        verifyCameraStatus(stopLocally = true)
    }

    private fun verifyCameraStatus(stopLocally: Boolean) {
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
        val workers = mutableListOf<Worker>()
        val camera = CameraBinding({ 0 }, {}, { true }, { _, _, _, report ->
            Worker(report).also(workers::add)
        }, MutableStateFlow(null), scope, {})
        val authority = Allowed(acceptsStop = !stopLocally)
        val endpoint = CameraEndpoint("a".repeat(64), 12345, 640, 480, 30, 1000, CameraLens.FRONT)
        val policy = MediaConsentPolicy<CameraAccessOffer>({ true }, LocalPermissionPrompts())
        val owner = Any()
        val offer = CameraAccessOffer(owner, CameraLens.FRONT, false, false, true, authority)
        policy.foreground(true)
        policy.observe(offer)
        val selection = MediaConsumerSelection({ policy.state.value }, { true }, ::CameraCaptureTarget)
        try {
            camera.start()
            compose.setContent { BlentTheme { CameraControls(camera, policy) } }
            compose.onNodeWithText("Start camera").performClick()
            compose.runOnIdle {
                val admitted = MediaConsumerPublication(owner, CameraCaptureTarget(endpoint, authority))
                camera.useTarget(checkNotNull(selection.project(admitted)))
            }
            compose.onNodeWithText("USB camera admitted; capture follows local permission and lifecycle.").assertExists()
            compose.runOnIdle { workers.single().report("Camera frames reaching fixture") }
            compose.onNodeWithText("Camera frames reaching fixture").assertExists()
            if (stopLocally) {
                compose.runOnIdle {
                    camera.shutdown()
                    assertNull(camera.selected)
                    assertEquals(1, authority.stopRequests)
                }
                compose.onNodeWithText("USB camera admitted; capture follows local permission and lifecycle.").assertExists()
                compose.onNodeWithText("Camera frames reaching fixture").assertDoesNotExist()
                compose.onNodeWithText("Worker stop requested.").assertExists()
                return
            }
            compose.runOnIdle { workers.single().finished.complete(IllegalStateException("Current camera failed")) }
            compose.onNodeWithText("Current camera failed").assertExists()
            compose.runOnIdle { camera.shutdown() }
            compose.onNodeWithText("Current camera failed").assertExists()
        } finally { camera.shutdown(); scope.cancel() }
    }
}
