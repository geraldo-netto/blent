@file:OptIn(androidx.compose.runtime.InternalComposeTracingApi::class)

package com.blent

import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.AndroidComposeTestRule
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.delay
import kotlinx.coroutines.withTimeout
import okhttp3.*
import okio.ByteString
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.LooperMode
import org.robolectric.util.ReflectionHelpers

@RunWith(com.blent.ComposeFixtureRunner::class)
// The Activity installs Compose during onCreate, unlike rule.setContent tests.
// Keep its AndroidUiDispatcher in a separate instrumented Robolectric sandbox:
// reusing that dispatcher across reset loopers poisons later Compose tests.
// https://github.com/robolectric/robolectric/issues/7055
@Config(sdk = [27, 34], qualifiers = "w960dp-h600dp-land",
    instrumentedPackages = ["androidx.compose.ui.platform"])
@LooperMode(LooperMode.Mode.PAUSED)
class ActivityUiContractTest {
    class CompositionTrace : androidx.compose.runtime.CompositionTracer {
        val starts = java.util.concurrent.atomic.AtomicInteger()
        val ends = java.util.concurrent.atomic.AtomicInteger()
        override fun isTraceInProgress() = true
        override fun traceEventStart(key: Int, dirty1: Int, dirty2: Int, info: String) { starts.incrementAndGet() }
        override fun traceEventEnd() { ends.incrementAndGet() }
    }

    class ActivityFixture : org.junit.rules.ExternalResource() {
        lateinit var controller: org.robolectric.android.controller.ActivityController<MainActivity>
        lateinit var prefs: Prefs
        internal lateinit var capture: TabletControl
        internal lateinit var remoteCapabilities: suspend (Int, Int, Int) -> org.json.JSONObject
        internal lateinit var receiver: VideoReceiver
        internal val socket = OfflineSocket()
        val trace = CompositionTrace()
        private var previousTracer: Any? = null
        private var stopped = false

        override fun before() {
            WorkerTestBridge.install()
            CameraOwner.reset()
            AudioOwner.reset()
            previousTracer = ReflectionHelpers.getStaticField(Class.forName("androidx.compose.runtime.ComposerKt"), "compositionTracer")
            androidx.compose.runtime.Composer.setTracer(trace)
            prefs = Prefs(RuntimeEnvironment.getApplication()).apply { checkUpdates = false }
            controller = Robolectric.buildActivity(MainActivity::class.java).create()
            val activity = controller.get()
            val original = ReflectionHelpers.getField<ControlSession>(activity.session, "control")
            val reports = ReflectionHelpers.getField<ControlCapabilityReports>(original, "capabilities")
            remoteCapabilities = ReflectionHelpers.getField(reports, "query")
            capture = TabletControl(WebSocket.Factory { _, _ -> socket })
            receiver = VideoReceiver { error("T497 no physical video connection") }
            activity.session.stop()
            ReflectionHelpers.setField(activity, "session", SessionCoordinator(prefs, { it() }, receiver, capture))
            controller.start().resume().visible()
        }

        fun stop() {
            if (stopped) return
            stopped = true
            val content = controller.get().findViewById<android.view.ViewGroup>(android.R.id.content)
            (content.getChildAt(0) as? androidx.compose.ui.platform.AbstractComposeView)?.disposeComposition()
            controller.pause().stop().destroy()
            org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle()
            CameraOwner.reset()
            AudioOwner.reset()
            ReflectionHelpers.setStaticField(Class.forName("androidx.compose.runtime.ComposerKt"), "compositionTracer", previousTracer)
            WorkerTestBridge.finishMetadata()
        }

        override fun after() = stop()
    }

    private val fixture = ActivityFixture()
    @get:Rule val compose = AndroidComposeTestRule(fixture) { it.controller.get() }

    internal class OfflineSocket : WebSocket {
        var retired = false
        override fun request() = Request.Builder().url("ws://localhost/").build()
        override fun queueSize() = 0L
        override fun send(text: String) = true
        override fun send(bytes: ByteString) = true
        override fun close(code: Int, reason: String?): Boolean { retired = true; return true }
        override fun cancel() { retired = true }
    }

    @Test fun t809_activityMetadataContractUsesRemoteWorker() = kotlinx.coroutines.runBlocking {
        assertEquals(640, fixture.remoteCapabilities(640, 480, 30).getInt("width"))
    }

    @Test fun t2494ActivityTeardownSettlesOriginalMetadataBeforeSandboxReset() = kotlinx.coroutines.runBlocking {
        val posted = CompletableDeferred<Unit>()
        val released = CompletableDeferred<WorkerQueries?>()
        // The main callback resumes retirement on this loop. Idling Android
        // alone cannot establish that the original coroutine has returned.
        val queries = WorkerQueries({ _, _ -> object : LifecycleRun {
            override suspend fun execute() {}
            override fun cancel() {}
            override suspend fun retire() {
                android.os.Handler(android.os.Looper.getMainLooper()).post { released.complete(metadataOwner()) }
                posted.complete(Unit)
                released.await()
            }
        } }, scope = this)
        assertNull(metadataOwner())
        ReflectionHelpers.setStaticField(RemoteMetadata::class.java, "owner", queries)
        try {
            fixture.remoteCapabilities(640, 480, 30)
            withTimeout(4000) { posted.await() }
            assertTrue(queries.busy)
            fixture.stop()
            assertTrue(released.isCompleted)
            assertSame(queries, released.await())
            assertFalse("T2494 activity teardown left metadata retirement pending", queries.busy)
            assertNull(metadataOwner())
        } finally {
            released.complete(null)
            withTimeout(4000) { while (queries.busy) delay(1) }
            if (metadataOwner() === queries) ReflectionHelpers.setStaticField(RemoteMetadata::class.java, "owner", null)
        }
    }

    private fun metadataOwner(): WorkerQueries? = ReflectionHelpers.getStaticField(RemoteMetadata::class.java, "owner")

    @Test fun t497_realActivityCompositionRoutesDisplayChangesAndRetiresItsSession() {
        val activity = compose.activity
        val prefs = fixture.prefs
        try {
            compose.onNodeWithText("⚙").performClick()
            compose.onNodeWithContentDescription("Brightness").performScrollTo()
                .performSemanticsAction(SemanticsActions.SetProgress) { it(25f) }
            compose.runOnIdle {
                assertEquals(25, prefs.brightnessPercent)
                assertEquals(0.25f, activity.window.attributes.screenBrightness, 0.001f)
                assertFalse(fixture.capture.control.isControlConnected())
            }
            compose.onNodeWithText("System default").performScrollTo().performClick().assertIsSelected()
            compose.runOnIdle { assertEquals(0f, prefs.displayRefreshRate, 0f) }
            compose.onNodeWithText("Done").performScrollTo().performClick()
            compose.onNodeWithText("Settings").assertDoesNotExist()
            compose.waitForIdle()
        } finally {
            fixture.stop()
        }
        assertTrue(fixture.socket.retired)
        assertNull(fixture.receiver.decoder.mediaCodec)
        assertTrue("T497 Activity composition never emitted its trace", fixture.trace.starts.get() > 0)
        assertEquals("T497 unbalanced Activity composition trace", fixture.trace.starts.get(), fixture.trace.ends.get())
    }

    // T1070: Drive the framework permission callback on both supported test SDKs.
    @Suppress("DEPRECATION")
    @Test fun t539_cameraSelectionUsesAndroidPermissionResultAndForegroundOwner() {
        val activity = compose.activity
        org.robolectric.Shadows.shadowOf(RuntimeEnvironment.getApplication())
            .denyPermissions(android.Manifest.permission.CAMERA)
        try {
            compose.runOnIdle {
                CameraInvitations.endpoint.value = CameraEndpoint("a".repeat(64), 12345, 1280, 720, 30, 3000, CameraLens.FRONT)
            }
            compose.onNodeWithText("⚙").performClick()
            compose.onNodeWithText("Configure cameras in the Cameras tab of Blent on your computer.").performScrollTo().assertExists()
            val permission = org.robolectric.Shadows.shadowOf(activity).nextStartedActivityForResult
            assertNotNull("T539 camera selection bypassed permission request", permission)
            assertNull(activity.cameras.selected)
            compose.runOnIdle {
                org.robolectric.Shadows.shadowOf(RuntimeEnvironment.getApplication())
                    .grantPermissions(android.Manifest.permission.CAMERA)
                activity.onRequestPermissionsResult(permission.requestCode,
                    arrayOf(android.Manifest.permission.CAMERA), intArrayOf(android.content.pm.PackageManager.PERMISSION_GRANTED))
            }
            compose.waitUntil(5000) {
                org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle()
                activity.cameras.status == "Front camera unavailable"
            }
            assertNull(activity.cameras.selected)
        } finally {
            CameraInvitations.endpoint.value = null
            fixture.stop()
        }
        assertNull(activity.cameras.endpoint)
    }

    // T1070: Drive the framework permission callback on both supported test SDKs.
    @Suppress("DEPRECATION")
    @Test fun t718_microphoneSelectionUsesActivityPermissionAndDenialStopsSharing() {
        val activity = compose.activity
        org.robolectric.Shadows.shadowOf(RuntimeEnvironment.getApplication())
            .denyPermissions(android.Manifest.permission.RECORD_AUDIO)
        try {
            compose.runOnIdle {
                AudioInvitations.microphone.value = AudioEndpoint("a".repeat(64), 12345, 1, 1, 40, false)
            }
            compose.waitForIdle()
            val permission = org.robolectric.Shadows.shadowOf(activity).nextStartedActivityForResult
            assertNotNull("T718 microphone selection bypassed permission request", permission)
            assertFalse(activity.microphone.sharing)
            compose.runOnIdle {
                activity.onRequestPermissionsResult(permission.requestCode,
                    arrayOf(android.Manifest.permission.RECORD_AUDIO),
                    intArrayOf(android.content.pm.PackageManager.PERMISSION_DENIED))
            }
            compose.waitForIdle()
            assertFalse(activity.microphone.sharing)
            assertTrue(activity.microphone.status.contains("permission", ignoreCase = true))
        } finally {
            AudioInvitations.microphone.value = null
            fixture.stop()
        }
        val slot = ReflectionHelpers.getField<ActivityPermissionSlot>(activity, "microphonePermission")
        assertNull(ReflectionHelpers.getField<LocalPermissionAttachment?>(slot, "attachment"))
    }

    @Test fun t961StoppedActivityCannotStopReplacementCameraOwner() {
        val app = RuntimeEnvironment.getApplication()
        org.robolectric.Shadows.shadowOf(app).grantPermissions(android.Manifest.permission.CAMERA)
        val old = fixture.controller
        val replacement = Robolectric.buildActivity(MainActivity::class.java).create()
        val activity = replacement.get()
        activity.session.stop()
        ReflectionHelpers.setField(activity, "session", SessionCoordinator(fixture.prefs, { it() },
            VideoReceiver { error("T961 no physical connection") }, TabletControl(WebSocket.Factory { _, _ -> OfflineSocket() })))
        replacement.start().resume()
        val endpoint = CameraEndpoint("ab".repeat(32), 12345, 640, 480, 30, 1000, CameraLens.FRONT)
        try {
            assertSame(old.get().cameras, activity.cameras)
            old.pause().stop()
            CameraInvitations.endpoint.value = endpoint
            org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle()
            assertEquals("T961 old Activity stop shut down replacement camera owner", endpoint, activity.cameras.endpoint)
        } finally {
            CameraInvitations.endpoint.value = null
            val content = activity.findViewById<android.view.ViewGroup>(android.R.id.content)
            (content.getChildAt(0) as? androidx.compose.ui.platform.AbstractComposeView)?.disposeComposition()
            replacement.pause().stop().destroy()
            old.start().resume()
        }
    }

}
