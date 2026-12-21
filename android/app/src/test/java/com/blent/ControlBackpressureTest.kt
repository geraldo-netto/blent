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
        val capture = TabletControl(WebSocket.Factory { _, listener ->
            Socket(listener).also { sockets.add(it); created.add(it) }
        }).apply { control.token = "a".repeat(64); control.setNativeResolution(100, 200) }
        fun connect(): Socket { capture.control.connect(); return sockets.last() }
        fun recover(): Socket = connect().also { it.open(); it.greet() }
    }

    @Test fun t2846ModeCommandsBelongToTheAuthenticatedOriginalSocket() {
        val connection = Connection()
        val control = connection.capture.control
        val first = connection.connect().also { it.open() }
        val command = """{"status":"tablet_resolution_request","id":1,"revision":2,"resolution":null}"""
        try {
            first.listener.onMessage(first, command)
            assertNull(control.tabletResolutionLink.value)
            first.greet()
            first.listener.onMessage(first, command)
            val original = checkNotNull(control.tabletResolutionLink.value)
            assertEquals(TabletResolutionRequest(1, 2, null), original.request)
            control.disconnect()
            val replacement = connection.recover()
            first.listener.onMessage(first, command)
            control.withTabletResolutionLink(original) { fail("old command applied") }
            control.sendTabletResolution(original.owner, JSONObject().put("type", "tablet_resolution_state"))
            assertNull(control.tabletResolutionLink.value?.request)
            assertFalse("tablet_resolution_state" in replacement.types())
        } finally { control.disconnect() }
    }

    @Test fun t2846ForegroundBindingPublishesAndConsumesAuthenticatedWindowRequests() {
        val window = Robolectric.buildActivity(android.app.Activity::class.java).create()
        val activity = window.get()
        val connection = Connection()
        val socket = connection.recover()
        val scope = kotlinx.coroutines.CoroutineScope(kotlinx.coroutines.Dispatchers.Main)
        val policy = ActivityWindowPolicy(activity, Prefs(activity))
        val binding = ActivityResolutionBinding(activity.getSystemService(android.hardware.display.DisplayManager::class.java),
            scope, connection.capture.control, policy, {})
        try {
            binding.start()
            binding.start()
            binding.focus(true)
            val ui = shadowOf(android.os.Looper.getMainLooper())
            ui.idle()
            val revision = socket.accepted.last().getLong("revision")
            socket.listener.onMessage(socket, """{"status":"tablet_resolution_request","id":1,"revision":$revision,"resolution":null}""")
            ui.idleFor(java.time.Duration.ofSeconds(3))
            val report = socket.accepted.last()
            assertEquals("applied", report.getString("result"))
            assertTrue(report.getBoolean("available"))
            assertTrue(binding.refreshRates.value.isNotEmpty())
            binding.onDisplayChanged(-1)
            binding.onDisplayAdded(policy.display().displayId)
            binding.onDisplayRemoved(policy.display().displayId)
            binding.focus(false)
            assertFalse(socket.accepted.last().getBoolean("available"))
        } finally {
            binding.stop()
            binding.stop()
            connection.capture.control.disconnect()
            window.destroy()
        }
    }

    @Suppress("DEPRECATION")
    @Test fun t1933_configurationChangeRefreshesTheNextHandshake() {
        val activity = Robolectric.buildActivity(MainActivity::class.java).create()
        val screen = activity.get()
        val display = shadowOf(screen.windowManager.defaultDisplay)
        try {
            val coordinator: SessionCoordinator = getField(screen, "session")
            val control: ControlSession = getField(coordinator, "control")
            display.setRealWidth(1280)
            display.setRealHeight(800)
            screen.onConfigurationChanged(screen.resources.configuration)
            assertEquals(1280 to 800, panelResolution(control))
            display.setRealWidth(900)
            display.setRealHeight(1600)
            screen.onConfigurationChanged(screen.resources.configuration)
            assertEquals(1600 to 900, panelResolution(control))
        } finally { activity.destroy() }
    }

    @Suppress("DEPRECATION")
    @Test fun t2849DisplayObservationUpdatesLogicalPixelsOnceAndKeepsPanelSize() {
        val window = Robolectric.buildActivity(MainActivity::class.java).create()
        val activity = window.get()
        val display = activity.windowManager.defaultDisplay
        val metrics = shadowOf(display)
        val binding: ActivityResolutionBinding = getField(activity, "tabletResolution")
        val control: ControlSession = getField(activity.session, "control")
        val socket = Socket(getField(control, "wsListener"))
        try {
            metrics.setXdpi(150f)
            metrics.setYdpi(150f)
            metrics.setRealWidth(1280)
            metrics.setRealHeight(800)
            activity.onConfigurationChanged(activity.resources.configuration)
            setField(control, "webSocket", socket)
            socket.open()
            socket.greet()
            val original = socket.resolutions().single()
            metrics.setRealWidth(960)
            metrics.setRealHeight(600)
            binding.onDisplayChanged(display.displayId)
            binding.onDisplayChanged(display.displayId)
            val reports = socket.resolutions()
            assertEquals(listOf(1280, 960), reports.map { it.getInt("width") })
            assertEquals(600, reports.last().getInt("height"))
            assertEquals(original.getInt("width_mm"), reports.last().getInt("width_mm"))
            assertEquals(original.getInt("height_mm"), reports.last().getInt("height_mm"))
        } finally {
            control.disconnect()
            window.destroy()
        }
    }

    private fun panelResolution(session: ControlSession): Pair<Int, Int> {
        val socket = Socket(getField(session, "wsListener"))
        setField(session, "webSocket", socket)
        try {
            socket.open()
            val resolution = socket.accepted.single { it.getString("type") == "resolution" }
            return resolution.getInt("width") to resolution.getInt("height")
        } finally { session.disconnect() }
    }

    @Test fun t1966_liveGeometryWaitsForGreetingAndDeduplicatesWireSnapshots() {
        val connection = Connection()
        val capture = connection.capture
        try {
            val socket = connection.connect().also { it.open() }
            capture.control.setNativeResolution(1280, 800, 218, 136)
            capture.control.setNativeResolution(1600, 900, 220, 140)
            assertEquals(listOf(100), socket.resolutions().map { it.getInt("width") })
            socket.greet()
            assertEquals(listOf(100, 1600), socket.resolutions().map { it.getInt("width") })
            capture.control.setNativeResolution(1600, 900, 220, 140)
            capture.control.setNativeResolution(1600, 900, 240, 150)
            capture.control.setNativeResolution(1920, 1080, 240, 150)
            assertEquals(listOf(100, 1600, 1600, 1920), socket.resolutions().map { it.getInt("width") })
            assertEquals(1080, socket.resolutions().last().getInt("height"))
            assertEquals(240, socket.resolutions().last().getInt("width_mm"))
            assertEquals(150, socket.resolutions().last().getInt("height_mm"))
            capture.control.setNativeResolution(1920, 1080, 0, 150)
            capture.control.setNativeResolution(1920, 1080, 240, 0)
            capture.control.setNativeResolution(0, 1080)
            assertEquals(5, socket.resolutions().size)
            assertFalse(socket.resolutions().last().has("width_mm"))
        } finally { capture.control.disconnect() }
    }

    @Test fun t1966_currentGeometryNeverPublishesThroughClosingOrReplacedSocket() {
        val connection = Connection()
        val capture = connection.capture
        try {
            val original = connection.recover()
            original.listener.onClosing(original, 1000, "T1966")
            capture.control.setNativeResolution(1280, 800)
            original.greet()
            assertFalse(capture.control.controlConnected.value)
            capture.control.disconnect()
            val replacement = connection.connect().also { it.open() }
            capture.control.setNativeResolution(1600, 900)
            original.open()
            original.greet()
            assertEquals(listOf(100), original.resolutions().map { it.getInt("width") })
            assertEquals(listOf(1280), replacement.resolutions().map { it.getInt("width") })
            replacement.greet()
            assertEquals(listOf(1280, 1600), replacement.resolutions().map { it.getInt("width") })
        } finally { capture.control.disconnect() }
    }

    @Test fun t1966_refusedLiveGeometryRetiresOriginalAndReplaysNewestAfterAuth() {
        val connection = Connection()
        val capture = connection.capture
        try {
            val original = connection.recover()
            original.rejectType = "resolution"
            capture.control.setNativeResolution(1280, 800)
            assertTrue(original.cancelled)
            capture.control.setNativeResolution(1920, 1080)
            val replacement = connection.recover()
            assertEquals(listOf("auth", "resolution"), replacement.types())
            assertEquals(1920, replacement.resolutions().single().getInt("width"))
            assertEquals(listOf(100), original.resolutions().map { it.getInt("width") })
        } finally { capture.control.disconnect() }
    }

    @Test fun t2733_panelObservationRefusalAndRetryKeepTheLatestValidPair() {
        var admit = false
        val attempts = mutableListOf<JSONObject>()
        val owner = PanelPublication { value -> attempts.add(value); admit }
        assertTrue(owner.publishPending())
        assertTrue(attempts.isEmpty())
        assertTrue(owner.remember(800, 600, 0, 100))
        assertFalse(owner.publishPending())
        assertFalse(attempts.single().has("width_mm"))
        assertFalse(attempts.single().has("height_mm"))
        assertTrue(owner.remember(960, 720, 180, 120))
        assertFalse(owner.remember(0, 1, 200, 300))
        admit = true
        assertTrue(owner.publishPending())
        assertTrue(owner.publishPending())
        assertEquals(2, attempts.size)
        val newest = attempts.last()
        assertEquals(960, newest.getInt("width"))
        assertEquals(720, newest.getInt("height"))
        assertEquals(180, newest.getInt("width_mm"))
        assertEquals(120, newest.getInt("height_mm"))
        owner.resetQueued()
        assertTrue(owner.publishPending())
        assertEquals(3, attempts.size)
        assertEquals(newest.toString(), attempts.last().toString())
    }

    @Test fun t629_openAndReconnectPublishPhysicalSizeAfterAuthentication() {
        val connection = Connection()
        val capture = connection.capture
        try {
            for ((widthMm, heightMm) in listOf(218 to 136, 0 to 136, 218 to 0)) {
                capture.control.setNativeResolution(1280, 800, widthMm, heightMm)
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
                capture.control.disconnect()
            }
        } finally { capture.control.disconnect() }
    }

    @Test fun t388_route_is_authenticated_generation_scoped_and_unknown_for_old_hosts() {
        val connection = Connection()
        val capture = connection.capture
        try {
            val socket = connection.connect().also { it.open() }
            socket.listener.onMessage(socket, """{"status":"mode","transport":"usb"}""")
            assertEquals(ControlConnection(), capture.control.connectionState.value)
            socket.listener.onMessage(socket, """{"status":"connected","transport":"network"}""")
            assertEquals(ControlConnection(true, StreamTransport.NETWORK), capture.control.connectionState.value)
            socket.listener.onMessage(socket, """{"status":"mode","pen_only":true}""")
            assertEquals(StreamTransport.NETWORK, capture.control.connectionState.value.transport)
            socket.listener.onClosing(socket, 1000, "T388")
            assertEquals(ControlConnection(), capture.control.connectionState.value)
            capture.control.disconnect()
            val next = connection.recover() // Old host with no transport field.
            assertEquals(ControlConnection(true), capture.control.connectionState.value)
            socket.listener.onMessage(socket, """{"status":"connected","transport":"usb"}""")
            assertEquals(ControlConnection(true), capture.control.connectionState.value)
            next.listener.onMessage(next, """{"status":"connected","transport":"usb"}""")
            assertEquals(StreamTransport.USB, capture.control.connectionState.value.transport)
            next.listener.onFailure(next, java.io.IOException("T388 disconnect"), null)
            assertEquals(ControlConnection(), capture.control.connectionState.value)
        } finally { capture.control.disconnect() }
    }

    @Test fun t387_rejectedHandshakeStopsAndRetainsPendingSettings() {
        for (kind in listOf("auth", "resolution", "config", "mode")) {
            val connection = Connection()
            val capture = connection.capture
            capture.control.sendConfig(2000, 30)
            capture.control.sendMode(true)
            try {
                val socket = connection.connect()
                socket.rejectType = kind
                socket.open()
                assertFalse("T387 rejected $kind left connection usable", capture.control.isControlConnected())
                assertTrue(socket.cancelled)
                assertEquals(kind, socket.attempted.last().getString("type"))
                socket.greet()
                assertFalse(capture.control.controlConnected.value)
                val next = connection.recover()
                assertEquals(listOf("auth", "resolution", "config", "mode"), next.types())
                assertTrue(next.accepted.last().getBoolean("pen_only"))
                capture.control.disconnect()
                assertEquals(listOf("auth", "resolution", "config"), connection.recover().types())
            } finally { capture.control.disconnect() }
        }
    }

    @Test fun t387_rejectedLiveSettingsReplayOnlyTheLatestChoice() {
        for (kind in listOf("config", "mode")) {
            val connection = Connection()
            val capture = connection.capture
            try {
                val socket = connection.recover()
                socket.rejectType = kind
                if (kind == "mode") capture.control.sendMode(true) else capture.control.sendConfig(2000, 30)
                assertFalse(capture.control.isControlConnected())
                assertFalse(capture.control.controlConnected.value)
                capture.control.sendConfig(4000, 60)
                capture.control.sendMode(false)
                val next = connection.recover()
                assertEquals(listOf("auth", "resolution", "config", "mode"), next.types())
                assertEquals(4000, next.accepted[2].getInt("bitrate"))
                assertFalse(next.accepted[3].getBoolean("pen_only"))
            } finally { capture.control.disconnect() }
        }
    }

    private fun touches(action: Int): MotionEvent = MotionEvent.obtain(
        0, 10, action, 2,
        Array(2) { index -> MotionEvent.PointerProperties().apply { id = index; toolType = MotionEvent.TOOL_TYPE_FINGER } },
        Array(2) { MotionEvent.PointerCoords().apply { x = 25f; y = 50f; pressure = 0.5f } },
        0, 0, 1f, 1f, 0, 0, 0, 0
    )

    private fun contact(capture: TabletControl, action: Int) {
        val event = touches(action)
        try { capture.input.handleMotionEvent(event, 100, 100) } finally { event.recycle() }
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
            assertFalse(capture.control.isControlConnected())
            assertTrue(socket.cancelled)
            val next = connection.recover()
            contact(capture, MotionEvent.ACTION_MOVE)
            assertEquals(listOf("auth", "resolution"), next.types())
            contact(capture, MotionEvent.ACTION_DOWN)
            assertEquals(0, next.accepted.last().getInt("slot"))
        } finally { capture.control.disconnect() }
    }

    @Test fun t2598_renderAckUsesExactUtf8BudgetAndKeepsOptionalWireFields() {
        val connection = Connection()
        val control = connection.capture.control
        val decoder = "decoder \"α/ 🧪\t\u0003"
        val expected = JSONObject().put("type", "rendered").put("decoder", decoder)
            .put("seq", 4_294_967_295L).put("decode_us", 0)
        val bytes = expected.toString().toByteArray(Charsets.UTF_8).size
        control.setQueueBudget(ControlCapacity.MIN)
        try {
            val socket = connection.recover()
            control.sendRendered(RenderAcknowledgement(Int.MIN_VALUE, -1) { true })
            val plain = socket.accepted.last()
            assertEquals(2_147_483_648L, plain.getLong("seq"))
            assertFalse(plain.has("decoder"))
            assertFalse(plain.has("decode_us"))

            socket.queued = ControlCapacity.MIN.toLong() - bytes
            control.sendRendered(RenderAcknowledgement(-1, 0, decoder) { true })
            val encoded = socket.accepted.last()
            assertEquals(listOf("auth", "resolution", "rendered", "rendered"), socket.types())
            assertEquals(expected.toString(), encoded.toString())
            assertEquals(ControlCapacity.MIN.toLong(), socket.queued)

            socket.queued = ControlCapacity.MIN.toLong() - bytes + 1
            control.sendRendered(RenderAcknowledgement(-1, 0, decoder) { true })
            assertEquals(4, socket.attempted.size)
            assertTrue(socket.cancelled)
            assertFalse(control.isControlConnected())
        } finally { control.disconnect() }
    }

    @Test fun t387_rejectedRenderAckRetiresSocketAndOldCallbacksStayStale() {
        val connection = Connection()
        val capture = connection.capture
        try {
            val socket = connection.recover()
            val generation = capture.control.connectionSnapshot
            socket.rejectType = "rendered"
            capture.control.sendRendered(RenderAcknowledgement(10, 20) { capture.control.isCurrentConnection(generation) })
            assertFalse(capture.control.isControlConnected())
            assertTrue(socket.cancelled)
            assertTrue(!capture.control.isCurrentConnection(generation))
            val next = connection.recover()
            val current = capture.control.connectionSnapshot
            socket.listener.onFailure(socket, java.io.IOException("late failure"), null)
            socket.listener.onClosed(socket, 1000, "late close")
            socket.open()
            assertEquals(current, capture.control.connectionSnapshot)
            capture.control.sendRendered(RenderAcknowledgement(11, 30) { capture.control.isCurrentConnection(current) })
            assertEquals(11, next.accepted.last().getInt("seq"))
        } finally { capture.control.disconnect() }
    }
    @Test fun t387_refusalSchedulesAutomaticRecoveryAndReportsQueuePressure() {
        val connection = Connection()
        val capture = connection.capture
        try {
            val socket = connection.recover()
            connection.created.clear()
            val before = socket.queueSize()
            socket.rejectType = "rendered"
            capture.control.sendRendered(RenderAcknowledgement(1, 10) { true })
            val stats = capture.control.statistics()
            assertEquals(2L, stats.accepted)
            assertEquals(1L, stats.rejected)
            assertEquals(before, stats.peakQueueBytes)
            assertEquals(0L, stats.queueBytes)
            val next = connection.created.poll(5, java.util.concurrent.TimeUnit.SECONDS)
            assertNotNull("T387 failed send must schedule reconnect", next)
            next!!.open()
            next.greet()
            assertTrue(capture.control.controlConnected.value)
            assertEquals(listOf("auth", "resolution"), next.types())
        } finally { capture.control.disconnect() }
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
            assertFalse(capture.control.controlConnected.value)
            old.listener.onMessage(old, """{"status":"connected"}""")
            assertTrue(capture.control.controlConnected.value)
            old.listener.onMessage(old, """{"status":"mode"}""")
            assertTrue(capture.control.controlConnected.value)
            capture.control.disconnect()
            assertFalse(capture.control.controlConnected.value)
            val next = connection.connect().also { it.open() }
            old.listener.onMessage(old, """{"status":"connected"}""")
            assertFalse(capture.control.controlConnected.value)
            next.listener.onMessage(next, """{"status":"connected"}""")
            assertTrue(capture.control.controlConnected.value)
        } finally { capture.control.disconnect() }
    }

    @Test fun t1039_faultyOptionalObserverCannotPreventControlRevocationAndOriginalClose() {
        val connection = Connection()
        val capture = connection.capture
        val original = connection.recover()
        capture.control.onDisplayActivityKnown = { error("T1039 observer fault") }
        try {
            val stopped = runCatching { capture.control.disconnect() }
            assertTrue("T1039 optional observer interrupted native control cleanup", stopped.isSuccess)
            assertFalse(capture.control.controlConnected.value)
            assertTrue(original.closed)
        } finally { capture.control.onDisplayActivityKnown = null; capture.control.disconnect() }
    }

}
