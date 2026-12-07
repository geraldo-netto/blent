package com.blent

import android.view.MotionEvent
import okhttp3.*
import okio.ByteString
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.util.ReflectionHelpers.getField
import org.robolectric.util.ReflectionHelpers.setField
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [27, 34])
class ControlBackpressureTest {
    private class Socket(val listener: WebSocketListener) : WebSocket {
        val attempted = mutableListOf<JSONObject>()
        val accepted = mutableListOf<JSONObject>()
        var rejectType: String? = null
        var closed = false
        var cancelled = false
        var queued = 0L
        override fun request() = Request.Builder().url(AdbDisplayRoutes.controlUrl).build()
        override fun queueSize() = queued
        override fun send(text: String): Boolean {
            val message = JSONObject(text)
            attempted.add(message)
            if (message.getString("type") == rejectType) return false
            accepted.add(message)
            queued += text.toByteArray(Charsets.UTF_8).size
            return true
        }
        override fun send(bytes: ByteString) = false
        override fun close(code: Int, reason: String?): Boolean { closed = true; return true }
        override fun cancel() { cancelled = true }
        fun open() {
            listener.onOpen(this, Response.Builder().request(request()).protocol(Protocol.HTTP_1_1)
                .code(101).message("Switching Protocols").build())
        }
        fun greet() { listener.onMessage(this, """{"status":"connected"}""") }
        fun types() = accepted.map { it.getString("type") }
        fun resolutions() = accepted.filter { it.getString("type") == "resolution" }
    }

    private class Connection {
        val sockets = mutableListOf<Socket>()
        val created = java.util.concurrent.LinkedBlockingQueue<Socket>()
        val capture = TouchCapture(WebSocket.Factory { _, listener ->
            Socket(listener).also { sockets.add(it); created.add(it) }
        }).apply { token = "a".repeat(64); setNativeResolution(100, 200) }
        fun connect(): Socket { capture.connect(); return sockets.last() }
        fun recover(): Socket = connect().also { it.open(); it.greet() }
    }

    @Suppress("DEPRECATION")
    @Test fun t1933_configurationChangeRefreshesTheNextHandshake() {
        val activity = Robolectric.buildActivity(MainActivity::class.java).create()
        val screen = activity.get()
        val display = shadowOf(screen.windowManager.defaultDisplay)
        try {
            val coordinator: SessionCoordinator = getField(screen, "session")
            val capture: TouchCapture = getField(coordinator, "touchCapture")
            display.setRealWidth(1280)
            display.setRealHeight(800)
            screen.onConfigurationChanged(screen.resources.configuration)
            assertEquals(1280 to 800, panelResolution(capture))
            display.setRealWidth(900)
            display.setRealHeight(1600)
            screen.onConfigurationChanged(screen.resources.configuration)
            assertEquals(1600 to 900, panelResolution(capture))
        } finally { activity.destroy() }
    }

    private fun panelResolution(capture: TouchCapture): Pair<Int, Int> {
        val session = capture.control
        val socket = Socket(getField(session, "wsListener"))
        setField(session, "webSocket", socket)
        try {
            socket.open()
            val resolution = socket.accepted.single { it.getString("type") == "resolution" }
            return resolution.getInt("width") to resolution.getInt("height")
        } finally { capture.disconnect() }
    }

    @Test fun t1966_liveGeometryWaitsForGreetingAndDeduplicatesWireSnapshots() {
        val connection = Connection()
        val capture = connection.capture
        try {
            val socket = connection.connect().also { it.open() }
            capture.setNativeResolution(1280, 800, 218, 136)
            capture.setNativeResolution(1600, 900, 220, 140)
            assertEquals(listOf(100), socket.resolutions().map { it.getInt("width") })
            socket.greet()
            assertEquals(listOf(100, 1600), socket.resolutions().map { it.getInt("width") })
            capture.setNativeResolution(1600, 900, 220, 140)
            capture.setNativeResolution(1600, 900, 240, 150)
            capture.setNativeResolution(1920, 1080, 240, 150)
            assertEquals(listOf(100, 1600, 1600, 1920), socket.resolutions().map { it.getInt("width") })
            assertEquals(1080, socket.resolutions().last().getInt("height"))
            assertEquals(240, socket.resolutions().last().getInt("width_mm"))
            assertEquals(150, socket.resolutions().last().getInt("height_mm"))
            capture.setNativeResolution(1920, 1080, 0, 150)
            capture.setNativeResolution(1920, 1080, 240, 0)
            capture.setNativeResolution(0, 1080)
            assertEquals(5, socket.resolutions().size)
            assertFalse(socket.resolutions().last().has("width_mm"))
        } finally { capture.disconnect() }
    }

    @Test fun t1966_currentGeometryNeverPublishesThroughClosingOrReplacedSocket() {
        val connection = Connection()
        val capture = connection.capture
        try {
            val original = connection.recover()
            original.listener.onClosing(original, 1000, "T1966")
            capture.setNativeResolution(1280, 800)
            original.greet()
            assertFalse(capture.controlConnected.value)
            capture.disconnect()
            val replacement = connection.connect().also { it.open() }
            capture.setNativeResolution(1600, 900)
            original.open()
            original.greet()
            assertEquals(listOf(100), original.resolutions().map { it.getInt("width") })
            assertEquals(listOf(1280), replacement.resolutions().map { it.getInt("width") })
            replacement.greet()
            assertEquals(listOf(1280, 1600), replacement.resolutions().map { it.getInt("width") })
        } finally { capture.disconnect() }
    }

    @Test fun t1966_refusedLiveGeometryRetiresOriginalAndReplaysNewestAfterAuth() {
        val connection = Connection()
        val capture = connection.capture
        try {
            val original = connection.recover()
            original.rejectType = "resolution"
            capture.setNativeResolution(1280, 800)
            assertTrue(original.cancelled)
            capture.setNativeResolution(1920, 1080)
            val replacement = connection.recover()
            assertEquals(listOf("auth", "resolution"), replacement.types())
            assertEquals(1920, replacement.resolutions().single().getInt("width"))
            assertEquals(listOf(100), original.resolutions().map { it.getInt("width") })
        } finally { capture.disconnect() }
    }

    @Test fun t629_openAndReconnectPublishPhysicalSizeAfterAuthentication() {
        val connection = Connection()
        val capture = connection.capture
        try {
            for ((widthMm, heightMm) in listOf(218 to 136, 0 to 136, 218 to 0)) {
                capture.setNativeResolution(1280, 800, widthMm, heightMm)
                val socket = connection.recover()
                assertEquals(listOf("auth", "resolution"), socket.types().take(2))
                val resolution = socket.accepted.single { it.getString("type") == "resolution" }
                assertEquals(1280, resolution.getInt("width"))
                assertEquals(800, resolution.getInt("height"))
                if (widthMm > 0 && heightMm > 0) {
                    assertEquals(widthMm, resolution.getInt("width_mm"))
                    assertEquals(heightMm, resolution.getInt("height_mm"))
                } else {
                    assertFalse(resolution.has("width_mm"))
                    assertFalse(resolution.has("height_mm"))
                }
                capture.disconnect()
            }
        } finally { capture.disconnect() }
    }

    @Test fun t388_route_is_authenticated_generation_scoped_and_unknown_for_old_hosts() {
        val connection = Connection()
        val capture = connection.capture
        try {
            val socket = connection.connect().also { it.open() }
            socket.listener.onMessage(socket, """{"status":"mode","transport":"usb"}""")
            assertEquals(ControlConnection(), capture.connectionState.value)
            socket.listener.onMessage(socket, """{"status":"connected","transport":"network"}""")
            assertEquals(ControlConnection(true, StreamTransport.NETWORK), capture.connectionState.value)
            socket.listener.onMessage(socket, """{"status":"mode","pen_only":true}""")
            assertEquals(StreamTransport.NETWORK, capture.connectionState.value.transport)
            socket.listener.onClosing(socket, 1000, "T388")
            assertEquals(ControlConnection(), capture.connectionState.value)
            capture.disconnect()
            val next = connection.recover() // Old host with no transport field.
            assertEquals(ControlConnection(true), capture.connectionState.value)
            socket.listener.onMessage(socket, """{"status":"connected","transport":"usb"}""")
            assertEquals(ControlConnection(true), capture.connectionState.value)
            next.listener.onMessage(next, """{"status":"connected","transport":"usb"}""")
            assertEquals(StreamTransport.USB, capture.connectionState.value.transport)
            next.listener.onFailure(next, java.io.IOException("T388 disconnect"), null)
            assertEquals(ControlConnection(), capture.connectionState.value)
        } finally { capture.disconnect() }
    }

    @Test fun t387_rejectedHandshakeStopsAndRetainsPendingSettings() {
        for (kind in listOf("auth", "resolution", "config", "mode")) {
            val connection = Connection()
            val capture = connection.capture
            capture.sendConfig(2000, 30)
            capture.sendMode(true)
            try {
                val socket = connection.connect()
                socket.rejectType = kind
                socket.open()
                assertFalse("T387 rejected $kind left connection usable", capture.isControlConnected())
                assertTrue(socket.cancelled)
                assertEquals(kind, socket.attempted.last().getString("type"))
                socket.greet()
                assertFalse(capture.controlConnected.value)
                val next = connection.recover()
                assertEquals(listOf("auth", "resolution", "config", "mode"), next.types())
                assertTrue(next.accepted.last().getBoolean("pen_only"))
                capture.disconnect()
                assertEquals(listOf("auth", "resolution", "config"), connection.recover().types())
            } finally { capture.disconnect() }
        }
    }

    @Test fun t387_rejectedLiveSettingsReplayOnlyTheLatestChoice() {
        for (kind in listOf("config", "mode")) {
            val connection = Connection()
            val capture = connection.capture
            try {
                val socket = connection.recover()
                socket.rejectType = kind
                if (kind == "mode") capture.sendMode(true) else capture.sendConfig(2000, 30)
                assertFalse(capture.isControlConnected())
                assertFalse(capture.controlConnected.value)
                capture.sendConfig(4000, 60)
                capture.sendMode(false)
                val next = connection.recover()
                assertEquals(listOf("auth", "resolution", "config", "mode"), next.types())
                assertEquals(4000, next.accepted[2].getInt("bitrate"))
                assertFalse(next.accepted[3].getBoolean("pen_only"))
            } finally { capture.disconnect() }
        }
    }

    private fun touches(action: Int): MotionEvent = MotionEvent.obtain(
        0, 10, action, 2,
        Array(2) { index -> MotionEvent.PointerProperties().apply { id = index; toolType = MotionEvent.TOOL_TYPE_FINGER } },
        Array(2) { MotionEvent.PointerCoords().apply { x = 25f; y = 50f; pressure = 0.5f } },
        0, 0, 1f, 1f, 0, 0, 0, 0
    )

    private fun contact(capture: TouchCapture, action: Int) {
        val event = touches(action)
        try { capture.handleMotionEvent(event, 100, 100) } finally { event.recycle() }
    }

    @Test fun t387_rejectedReleaseRetiresTheWholeGestureWithoutReplayingIt() {
        val connection = Connection()
        val capture = connection.capture
        try {
            val socket = connection.recover()
            contact(capture, MotionEvent.ACTION_DOWN)
            contact(capture, MotionEvent.ACTION_POINTER_DOWN or (1 shl MotionEvent.ACTION_POINTER_INDEX_SHIFT))
            socket.rejectType = "touch"
            contact(capture, MotionEvent.ACTION_CANCEL)
            assertFalse(capture.isControlConnected())
            assertTrue(socket.cancelled)
            val next = connection.recover()
            contact(capture, MotionEvent.ACTION_MOVE)
            assertEquals(listOf("auth", "resolution"), next.types())
            contact(capture, MotionEvent.ACTION_DOWN)
            assertEquals(0, next.accepted.last().getInt("slot"))
        } finally { capture.disconnect() }
    }

    @Test fun t387_rejectedRenderAckRetiresSocketAndOldCallbacksStayStale() {
        val connection = Connection()
        val capture = connection.capture
        try {
            val socket = connection.recover()
            val generation = capture.connectionSnapshot
            socket.rejectType = "rendered"
            capture.sendRendered(10, 20)
            assertFalse(capture.isControlConnected())
            assertTrue(socket.cancelled)
            assertTrue(!capture.isCurrentConnection(generation))
            val next = connection.recover()
            val current = capture.connectionSnapshot
            socket.listener.onFailure(socket, java.io.IOException("late failure"), null)
            socket.listener.onClosed(socket, 1000, "late close")
            socket.open()
            assertEquals(current, capture.connectionSnapshot)
            capture.sendRendered(11, 30)
            assertEquals(11, next.accepted.last().getInt("seq"))
        } finally { capture.disconnect() }
    }
    @Test fun t387_refusalSchedulesAutomaticRecoveryAndReportsQueuePressure() {
        val connection = Connection()
        val capture = connection.capture
        try {
            val socket = connection.recover()
            connection.created.clear()
            val before = socket.queueSize()
            socket.rejectType = "rendered"
            capture.sendRendered(1, 10)
            val stats = capture.control.statistics()
            assertEquals(2L, stats.accepted)
            assertEquals(1L, stats.rejected)
            assertEquals(before, stats.peakQueueBytes)
            assertEquals(0L, stats.queueBytes)
            val next = connection.created.poll(5, java.util.concurrent.TimeUnit.SECONDS)
            assertNotNull("T387 failed send must schedule reconnect", next)
            next!!.open()
            next.greet()
            assertTrue(capture.controlConnected.value)
            assertEquals(listOf("auth", "resolution"), next.types())
        } finally { capture.disconnect() }
    }

    @Test fun t387_statisticsUseBoundedScalarsAndClampFutureSamples() {
        val stats = ControlStatistics()
        stats.record(true, 10, 30, 15)
        stats.record(true, 5, 20, -2)
        stats.record(false, 20, 20, null)
        assertEquals(ControlStatisticsSnapshot(2, 1, 7, 30, 2, 15, 15), stats.snapshot(7))
    }

    @Test fun t1039_originalControlResetAndStaleGreetingCannotGrant() {
        val connection = Connection()
        val capture = connection.capture
        try {
            val old = connection.connect().also { it.open() }
            assertFalse(capture.controlConnected.value)
            old.listener.onMessage(old, """{"status":"connected"}""")
            assertTrue(capture.controlConnected.value)
            old.listener.onMessage(old, """{"status":"mode"}""")
            assertTrue(capture.controlConnected.value)
            capture.disconnect()
            assertFalse(capture.controlConnected.value)
            val next = connection.connect().also { it.open() }
            old.listener.onMessage(old, """{"status":"connected"}""")
            assertFalse(capture.controlConnected.value)
            next.listener.onMessage(next, """{"status":"connected"}""")
            assertTrue(capture.controlConnected.value)
        } finally { capture.disconnect() }
    }

    @Test fun t1039_faultyOptionalObserverCannotPreventControlRevocationAndOriginalClose() {
        val connection = Connection()
        val capture = connection.capture
        val original = connection.recover()
        capture.onDisplayActivityKnown = { error("T1039 observer fault") }
        try {
            val stopped = runCatching { capture.disconnect() }
            assertTrue("T1039 optional observer interrupted native control cleanup", stopped.isSuccess)
            assertFalse(capture.controlConnected.value)
            assertTrue(original.closed)
        } finally { capture.onDisplayActivityKnown = null; capture.disconnect() }
    }

}
