package com.blent

import kotlinx.coroutines.*
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.*
import org.robolectric.annotation.Config
import java.net.ServerSocket
import java.nio.ByteBuffer
import java.util.concurrent.atomic.AtomicBoolean

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [27, 34])
class AudioCaptureTest {
    @Test fun t2032StopAfterGrantPreventsNativeStart() = runBlocking(Dispatchers.IO) {
        ServerSocket(0).use { server ->
            val owner = AudioResources()
            var starts = 0
            var closes = 0
            val endpoint = AudioEndpoint("a".repeat(64), server.localPort, 1, 1, 40, false)
            val capture = AudioCapture(RuntimeEnvironment.getApplication(), { wire, source ->
                wire.negotiate(source)
                owner.cancel()
            }) { _, _ -> object : MicrophoneDevice {
                override val capabilities = 5
                override val aecEnabled = false
                override val actualRoute: String? = null
                override fun start() { starts++ }
                override suspend fun read(output: ShortArray) { fail("unexpected microphone read") }
                override fun close() { closes++ }
            } }
            val peer = async(Dispatchers.IO) { server.accept().use { socket ->
                socket.getInputStream().readNBytes(76)
                socket.getOutputStream().write(grant(endpoint))
                assertEquals(-1, socket.getInputStream().read())
            } }
            capture.run(endpoint, AudioPreferences(), owner, {})
            peer.await()
            assertEquals(0, starts)
            assertEquals(1, closes)
        }
    }

    @Test fun t2032LocalMicrophoneWorkerHonorsStopAndPermissionBeforeStart() = runBlocking(Dispatchers.IO) {
        val app = RuntimeEnvironment.getApplication()
        Shadows.shadowOf(app).denyPermissions(android.Manifest.permission.RECORD_AUDIO)
        ServerSocket(0).use { server ->
            val endpoint = AudioEndpoint("a".repeat(64), server.localPort, 1, 1, 40, false)
            fun worker() = LocalMediaRuns.create(app, MediaTask.Audio(endpoint, AudioPreferences()), null) {
                fail("Microphone status after Stop or permission denial")
            }
            val stopped = worker()
            stopped.cancel()
            try { stopped.execute(); fail("Stopped worker connected") }
            catch (_: java.net.SocketException) {} finally { stopped.retire() }
            val peer = async { server.accept().use { it.getInputStream().readNBytes(76) } }
            val denied = worker()
            try { denied.execute(); fail("Microphone opened without permission") }
            catch (_: SecurityException) {} finally { denied.retire() }
            assertEquals(0, peer.await()[72].toInt())
        }
    }

    @Test fun t2032LocalStopAfterAdmittedStartClosesTheOriginalConnection() = runBlocking(Dispatchers.IO) {
        val app = RuntimeEnvironment.getApplication()
        Shadows.shadowOf(app).grantPermissions(android.Manifest.permission.RECORD_AUDIO)
        ServerSocket(0).use { server ->
            val endpoint = AudioEndpoint("a".repeat(64), server.localPort, 1, 1, 40, false)
            val peer = async { server.accept().use { socket ->
                socket.soTimeout = 2000
                assertEquals(76, socket.getInputStream().readNBytes(76).size)
                socket.getOutputStream().write(grant(endpoint))
                assertEquals(-1, socket.getInputStream().read())
            } }
            var reports = 0
            lateinit var run: LifecycleRun
            run = LocalMediaRuns.create(app, MediaTask.Audio(endpoint, AudioPreferences(builtIn = false)), null) {
                assertTrue(it is WorkerEvent.Status)
                reports++
                run.cancel()
            }
            try { run.execute() } finally { run.retire() }
            peer.await()
            assertEquals(1, reports)
        }
    }

    private fun grant(endpoint: AudioEndpoint): ByteArray = endpoint.token.toByteArray() +
        ByteBuffer.allocate(92).put("BLAUD002".toByteArray()).put("b".repeat(64).toByteArray())
            .putLong(1).put(1).put(1).putInt(48000).putShort(480).put(1).put(0).putShort(40).array()

    @Test fun t724_partialGrantCannotRestartReadinessDeadline() = runBlocking {
        ServerSocket(0).use { server ->
            val endpoint = AudioEndpoint("a".repeat(64), server.localPort, 1, 1, 40, false)
            val started = AtomicBoolean(false)
            val capture = AudioCapture(RuntimeEnvironment.getApplication()) { _, _ -> object : MicrophoneDevice {
                override val capabilities = 5
                override val aecEnabled = false
                override val actualRoute: String? = null
                override fun start() { started.set(true) }
                override suspend fun read(output: ShortArray) { error("T724 late grant reached capture") }
                override fun close() {}
            } }
            val peer = async(Dispatchers.IO) { server.accept().use { socket ->
                socket.getInputStream().readNBytes(76)
                val hello = ByteBuffer.allocate(92).put("BLAUD002".toByteArray()).put("b".repeat(64).toByteArray())
                    .putLong(1).put(1).put(1).putInt(48000).putShort(480).put(1).put(0).putShort(40).array()
                for (part in (endpoint.token.toByteArray() + hello).toList().chunked(32)) {
                    Thread.sleep(1100)
                    if (runCatching { socket.getOutputStream().write(part.toByteArray()) }.isFailure) break
                }
            } }
            try { capture.run(endpoint, AudioPreferences(), AudioResources(), {}); fail("partial grant must time out") }
            catch (_: java.net.SocketTimeoutException) { assertFalse(started.get()) }
            finally { peer.await() }
        }
    }

    @Test fun t724_nativeReadinessMayUseTheAcceptedFiveSecondBudget() = runBlocking {
        ServerSocket(0).use { server ->
            val endpoint = AudioEndpoint("a".repeat(64), server.localPort, 1, 1, 40, false)
            val closed = AtomicBoolean(false)
            val capture = AudioCapture(RuntimeEnvironment.getApplication()) { _, _ -> object : MicrophoneDevice {
                override val capabilities = 5
                override val aecEnabled = false
                override val actualRoute: String? = null
                override fun start() {}
                override suspend fun read(output: ShortArray) { error("T724 reached capture") }
                override fun close() { closed.set(true) }
            } }
            val peer = async(Dispatchers.IO) { server.accept().use { socket ->
                assertEquals(76, socket.getInputStream().readNBytes(76).size)
                Thread.sleep(2200)
                socket.getOutputStream().write(grant(endpoint))
            } }
            try { capture.run(endpoint, AudioPreferences(), AudioResources(), {}); fail("capture fixture must stop") }
            catch (error: IllegalStateException) { assertEquals("T724 reached capture", error.message) }
            finally { peer.await() }
            assertTrue(closed.get())
        }
    }

    @Test fun t718_permissionReadyGrantPrecedesCaptureAndDisconnectReleases() = runBlocking {
        val app = RuntimeEnvironment.getApplication()
        for (aec in listOf(false, true)) ServerSocket(0).use { server ->
            val endpoint = AudioEndpoint("a".repeat(64), server.localPort, 1, 1, 40, false)
            val started = AtomicBoolean(false); val closed = AtomicBoolean(false)
            val resources = AudioResources(); var reads = 0; var detail = ""
            val capture = AudioCapture(app) { _, _ -> object : MicrophoneDevice {
                override val capabilities = 5
                override val aecEnabled = aec
                override val actualRoute: String? = null
                override fun start() { started.set(true) }
                override suspend fun read(output: ShortArray) {
                    check(started.get()); if (reads++ > 0) error("fixture done")
                    output.fill(123)
                }
                override fun close() { closed.set(true) }
            } }
            val peer = async(Dispatchers.IO) {
                server.accept().use { socket ->
                    val input = socket.getInputStream(); assertEquals(76, input.readNBytes(76).size)
                    assertFalse("T718 microphone started before authenticated grant", started.get())
                    val hello = ByteBuffer.allocate(92).put("BLAUD002".toByteArray()).put("b".repeat(64).toByteArray())
                        .putLong(1).put(1).put(1).putInt(48000).putShort(480).put(1).put(0).putShort(40).array()
                    socket.getOutputStream().write(endpoint.token.toByteArray() + hello)
                    val packet = input.readNBytes(1012)
                    assertEquals(1012, packet.size); assertEquals(123.toByte(), packet[52])
                }
            }
            try { capture.run(endpoint, AudioPreferences(), resources, { detail = it }); fail("expected EOF") }
            catch (error: IllegalStateException) { assertEquals("fixture done", error.message) }
            peer.await(); assertFalse(resources.hasAttachedSocket); assertTrue(closed.get()); assertTrue(detail.contains("Microphone sharing"))
            assertTrue("T2392 requested route missing: $detail", detail.contains("requested: built-in microphone"))
            assertTrue("T2392 unknown actual route missing: $detail", detail.contains("actual: unknown"))
        }
    }
    @Test fun t2392ObservedRouteUpdatesStatusOnceAndPreservesPreference() = runBlocking {
        ServerSocket(0).use { server ->
            val endpoint = AudioEndpoint("a".repeat(64), server.localPort, 1, 1, 40, false)
            val reports = mutableListOf<String>()
            val resources = AudioResources()
            val capture = AudioCapture(RuntimeEnvironment.getApplication()) { _, _ -> object : MicrophoneDevice {
                override val capabilities = 5
                override val aecEnabled = false
                override var actualRoute: String? = null
                private var reads = 0
                override fun start() {}
                override fun close() {}
                override suspend fun read(output: ShortArray) {
                    check(reads++ < 2) { "fixture complete" }
                    org.robolectric.shadows.ShadowSystemClock.advanceBy(java.time.Duration.ofMillis(10))
                    actualRoute = "USB microphone"
                }
            } }
            val peer = async(Dispatchers.IO) {
                server.accept().use { socket ->
                    socket.soTimeout = 2000
                    val input = socket.getInputStream()
                    assertEquals(76, input.readNBytes(76).size)
                    socket.getOutputStream().write(grant(endpoint))
                    assertEquals(2024, input.readNBytes(2024).size)
                }
            }
            val outcome = runCatching { capture.run(endpoint, AudioPreferences(), resources, reports::add) }
            peer.await()
            assertEquals("fixture complete", outcome.exceptionOrNull()?.message)
            assertEquals(2, reports.size)
            assertTrue(reports.all { it.contains("requested: built-in microphone") })
            assertTrue(reports[0].endsWith("actual: unknown"))
            assertTrue(reports[1].endsWith("actual: USB microphone"))
            assertFalse(resources.hasAttachedSocket)
        }
    }

    @Test fun t718_nativeOpenFailureReportsUnsupportedAndClosesSocket() = runBlocking {
        ServerSocket(0).use { server ->
            val endpoint = AudioEndpoint("a".repeat(64), server.localPort, 1, 1, 40, false)
            val peer = async(Dispatchers.IO) { server.accept().use { it.getInputStream().readNBytes(76) } }
            val resources = AudioResources()
            val capture = AudioCapture(RuntimeEnvironment.getApplication()) { _, _ -> error("unavailable") }
            try { capture.run(endpoint, AudioPreferences(), resources, {}); fail("open failure") }
            catch (error: IllegalStateException) { assertEquals("unavailable", error.message) }
            assertEquals(0, peer.await()[72].toInt()); assertFalse(resources.hasAttachedSocket)
        }
    }
    @Test fun t718_stopAtReadinessRetiresWithoutTakingFirstSample() = runBlocking(Dispatchers.IO) {
        ServerSocket(0).use { server ->
            val endpoint = AudioEndpoint("a".repeat(64), server.localPort, 1, 1, 40, false)
            val resources = AudioResources(); var closed = false
            val capture = AudioCapture(RuntimeEnvironment.getApplication()) { _, _ -> object : MicrophoneDevice {
                override val capabilities = 5
                override val aecEnabled = false
                override val actualRoute: String? = null
                override fun start() {}
                override suspend fun read(output: ShortArray) { fail("T718 Stop allowed a new native read") }
                override fun close() { closed = true }
            } }
            val peer = async(Dispatchers.IO) { server.accept().use { socket ->
                socket.getInputStream().readNBytes(76)
                socket.getOutputStream().write(grant(endpoint))
                assertEquals(-1, socket.getInputStream().read())
            } }
            capture.run(endpoint, AudioPreferences(), resources, { resources.cancel() })
            peer.await(); assertTrue(closed); assertFalse(resources.hasAttachedSocket)
        }
    }

}
