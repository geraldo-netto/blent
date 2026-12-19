package com.blent

import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createComposeRule
import okhttp3.*
import okio.ByteString
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.annotation.Config
import org.robolectric.annotation.LooperMode

@RunWith(com.blent.ComposeFixtureRunner::class)
@Config(sdk = [27, 34])
@LooperMode(LooperMode.Mode.PAUSED)
class CalibrationStartupTest {
    @get:Rule val compose = createComposeRule()
    private class Socket(val listener: WebSocketListener) : WebSocket {
        override fun request() = Request.Builder().url("ws://localhost/").build()
        override fun queueSize() = 0L
        override fun send(text: String) = true
        override fun send(bytes: ByteString) = true
        override fun close(code: Int, reason: String?) = true
        override fun cancel() {}
        // T2024: control authentication accepts the greeting after WebSocket onOpen.
        fun open() = listener.onOpen(this, Response.Builder().request(request())
            .protocol(Protocol.HTTP_1_1).code(101).message("Switching Protocols").build())
        fun greet(extra: String) = listener.onMessage(this,
            """{"status":"connected","codec":"h264","pen_only":false,$extra}""")
    }
    @Test fun t714_trialsKeepOneCalibrationScreenUntilFinalSelection() {
        val sockets = mutableListOf<Socket>()
        val capture = TabletControl(WebSocket.Factory { _, listener -> Socket(listener).also { sockets.add(it) } })
        val receiver = VideoReceiver { error("T714: no physical socket") }
        val presentation = StreamPresentation(receiver, capture.control, capture.input)
        capture.control.connect()
        compose.setContent { BlentTheme { BlentMain({}, presentation = presentation) } }
        try {
            compose.runOnIdle { sockets.last().open(); sockets.last().greet("\"calibrating\":true") }
            compose.onNodeWithText("Optimizing display…").assertIsDisplayed()
            repeat(6) {
                compose.runOnIdle { receiver.onConnected!!.invoke() }
                compose.onNodeWithText("Optimizing display…").assertIsDisplayed()
                compose.onNodeWithText("Waiting for your computer…").assertDoesNotExist()
                compose.runOnIdle { receiver.onDisconnected!!.invoke() }
                compose.onNodeWithText("Optimizing display…").assertIsDisplayed()
            }
            compose.runOnIdle { sockets.last().greet("\"calibrating\":false"); receiver.onConnected!!.invoke() }
            compose.onNodeWithText("Optimizing display…").assertDoesNotExist()
            compose.onNodeWithText("Waiting for your computer…").assertDoesNotExist()
            compose.runOnIdle { receiver.onDisconnected!!.invoke() }
            compose.onNodeWithText("Waiting for your computer…").assertIsDisplayed()
        } finally { capture.control.disconnect(); receiver.stop() }
    }
    @Test fun t714_timeoutDoesNotResetOnTrialUpdatesAndDisconnectRetiresState() {
        val sockets = mutableListOf<Socket>()
        val capture = TabletControl(WebSocket.Factory { _, listener -> Socket(listener).also { sockets.add(it) } })
        val presentation = StreamPresentation(null, capture.control, capture.input)
        capture.control.connect()
        compose.setContent { BlentTheme { BlentMain({}, presentation = presentation) } }
        try {
            compose.runOnIdle { sockets.last().open(); sockets.last().greet("\"calibrating\":true") }
            compose.onNodeWithText("Optimizing display…").assertIsDisplayed()
            compose.mainClock.advanceTimeBy(60_000)
            compose.runOnIdle { sockets.last().greet("\"calibrating\":true") }
            compose.mainClock.advanceTimeBy(60_500)
            compose.onNodeWithText("Display optimization timed out. Reconnect to try again.").assertIsDisplayed()
            val retired = sockets.last()
            compose.runOnIdle { capture.control.disconnect(); capture.control.connect(); retired.greet("\"calibrating\":true") }
            compose.onNodeWithText("Waiting for your computer…").assertIsDisplayed()
            compose.runOnIdle { sockets.last().open(); sockets.last().greet("\"calibrating\":true") }
            compose.onNodeWithText("Optimizing display…").assertIsDisplayed()
            compose.runOnIdle { sockets.last().listener.onClosing(sockets.last(), 1000, "retired") }
            compose.onNodeWithText("Waiting for your computer…").assertIsDisplayed()
        } finally { capture.control.disconnect() }
    }

    @Test fun t714_malformedMetadataAndLegacyPeersCannotSuppressConnectionStatus() {
        val sockets = mutableListOf<Socket>()
        val capture = TabletControl(WebSocket.Factory { _, listener -> Socket(listener).also { sockets.add(it) } })
        capture.control.connect()
        try {
            val socket = sockets.last()
            socket.open()
            for (value in listOf("null", "-1", "1", "[]", "{}", "\"true\"", "false")) {
                socket.greet("\"calibrating\":true")
                assertTrue(capture.control.calibrating.value)
                socket.greet("\"calibrating\":$value")
                assertFalse("T714 invalid calibration metadata: $value", capture.control.calibrating.value)
            }
            capture.control.disconnect(); capture.control.connect()
            sockets.last().open()
            sockets.last().greet("\"touch\":true")
            assertFalse(capture.control.calibrating.value)
            assertEquals("Reconnecting to your computer…", connectionTitle(true, true, true))
        } finally { capture.control.disconnect() }
    }

    @Test fun t715_calibrationCompletionNeverFadesThroughWaitingScreen() {
        val sockets = mutableListOf<Socket>()
        val capture = TabletControl(WebSocket.Factory { _, listener -> Socket(listener).also { sockets.add(it) } })
        val receiver = VideoReceiver { error("T715: no physical socket") }
        capture.control.connect()
        compose.setContent { BlentTheme { BlentMain({}, presentation = StreamPresentation(receiver, capture.control, capture.input)) } }
        try {
            compose.runOnIdle {
                sockets.last().open()
                sockets.last().greet("\"calibrating\":true")
                receiver.onConnected!!.invoke()
            }
            compose.onNodeWithText("Optimizing display…").assertIsDisplayed()
            compose.mainClock.autoAdvance = false
            compose.runOnIdle { sockets.last().greet("\"calibrating\":false") }
            compose.mainClock.advanceTimeByFrame()
            compose.mainClock.advanceTimeByFrame()
            compose.onNodeWithText("Waiting for your computer…").assertDoesNotExist()
        } finally { compose.mainClock.autoAdvance = true; capture.control.disconnect(); receiver.stop() }
    }

    @Test fun t2739_videoRecoveryKeepsAuthenticatedDisplayOutOfSetup() {
        val sockets = mutableListOf<Socket>()
        val capture = TabletControl(WebSocket.Factory { _, listener -> Socket(listener).also { sockets.add(it) } })
        val receiver = VideoReceiver { error("No physical socket expected") }
        val presentation = StreamPresentation(receiver, capture.control, capture.input)
        capture.control.connect()
        compose.setContent { BlentTheme { BlentMain({}, presentation = presentation) } }
        val setup = compose.onNodeWithText("Waiting for your computer…")
        val recovery = compose.onNodeWithText("Restoring video…")
        try {
            compose.runOnIdle {
                sockets.last().open()
                sockets.last().greet(""""display_activity":{"version":1,"revision":1,"stopped":0,"active":true}""")
                receiver.onConnected!!.invoke()
            }
            setup.assertDoesNotExist()
            compose.runOnIdle { receiver.onDisconnected!!.invoke() }
            setup.assertDoesNotExist()
            recovery.assertIsDisplayed()
            compose.runOnIdle { receiver.onConnected!!.invoke() }
            recovery.assertDoesNotExist()
            compose.runOnIdle { receiver.onDisconnected!!.invoke() }
            recovery.assertIsDisplayed()
            compose.runOnIdle {
                val socket = sockets.last()
                socket.listener.onMessage(socket, """{"status":"display_activity","display_activity":{"version":1,"revision":2,"stopped":1,"active":false}}""")
            }
            setup.assertIsDisplayed()
            recovery.assertDoesNotExist()
        } finally { capture.control.disconnect(); receiver.stop() }
    }

}
