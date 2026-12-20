package com.blent

import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.ServerSocket
import java.net.Socket
import java.nio.ByteBuffer
import kotlinx.coroutines.*
import okio.Buffer
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [27, 34])
class CameraRecoveryTest {
    @Test fun t1918_refusedReconnectDoesNotSpendBothRetries() = runBlocking {
        val owner = CameraResources()
        var attempts = 0
        val failure = Socket().use { reserved ->
            reserved.bind(InetSocketAddress(InetAddress.getLoopbackAddress(), 0))
            runCatching {
                CameraRecovery.run(owner) { resources ->
                    when (++attempts) {
                        1 -> CameraLink(CameraPacketOutput(Buffer()), Buffer()).send(ByteBuffer.wrap(byteArrayOf(1)), 0, 1, 0)
                        2 -> {
                            val endpoint = CameraEndpoint("a".repeat(64), reserved.localPort, 640, 360, 30, 1000)
                            CameraWire.connect(endpoint, CameraLens.FRONT, 0, resources,
                                CameraTuningFixture.capabilities, CameraTuningFixture.geometry, "fixture", 3000)
                        }
                        else -> acceptHealthyReconnect(resources)
                    }
                    error("unexpected active attempt")
                }
            }.exceptionOrNull()
        }
        owner.close()
        assertEquals(3, attempts)
        assertEquals("second reconnect reached", failure?.message)
    }

    private fun acceptHealthyReconnect(resources: CameraResources): Nothing {
        val worker = java.util.concurrent.Executors.newSingleThreadExecutor()
        try {
            ServerSocket(0).use { server ->
                val reply = worker.submit {
                    server.accept().use { peer ->
                        peer.soTimeout = 3000
                        val header = ByteArray(113)
                        java.io.DataInputStream(peer.getInputStream()).readFully(header)
                        peer.getOutputStream().write("OK".toByteArray())
                    }
                }
                val endpoint = CameraEndpoint("a".repeat(64), server.localPort, 640, 360, 30, 1000)
                CameraWire.connect(endpoint, CameraLens.FRONT, 0, resources,
                    CameraTuningFixture.capabilities, CameraTuningFixture.geometry, "fixture", 3000)
                reply.get(5, java.util.concurrent.TimeUnit.SECONDS)
                error("second reconnect reached")
            }
        } finally { worker.shutdown() }
    }

    @Test fun t1462_transportRetryWaitsBeyondBackoffForOriginalDevice() {
        val original = Any()
        val requested = java.util.concurrent.CountDownLatch(1)
        val closure = CameraClosure<Any> { requested.countDown() }
        closure.bind(original)
        val calls = java.util.concurrent.atomic.AtomicInteger()
        val owner = CameraResources()
        val executor = java.util.concurrent.Executors.newSingleThreadExecutor()
        val worker = executor.submit {
            runBlocking {
                try {
                    CameraRecovery.run(owner) { resources ->
                        if (calls.incrementAndGet() == 1) {
                            resources.own { closure.close(original) }
                            throw CameraTransportException("retry")
                        }
                        error("second attempt reached")
                    }
                } catch (_: IllegalStateException) {} finally { owner.close() }
            }
        }
        try {
            assertTrue(requested.await(5, java.util.concurrent.TimeUnit.SECONDS))
            assertThrows(java.util.concurrent.TimeoutException::class.java) {
                worker.get(350, java.util.concurrent.TimeUnit.MILLISECONDS)
            }
            assertEquals(1, calls.get())
            closure.completed(original)
            worker.get(5, java.util.concurrent.TimeUnit.SECONDS)
            assertEquals(2, calls.get())
        } finally { closure.completed(original); executor.shutdown(); executor.awaitTermination(5, java.util.concurrent.TimeUnit.SECONDS) }
    }

    @Test fun t707_nativeFailureCannotBecomeATransportRetry() = runBlocking {
        val owner = CameraResources()
        var attempts = 0
        val failure = runCatching {
            CameraRecovery.run(owner) { owned ->
                attempts++
                owned.cancel(IllegalStateException("Camera disconnected"))
                throw CameraTransportException("socket interrupted")
            }
        }.exceptionOrNull()
        owner.close()
        assertEquals(1, attempts)
        assertEquals("Camera disconnected", failure?.message)
    }

    @Test fun t617_retriesRetireEveryGenerationAndStopAtBound() = runBlocking {
        val owner = CameraResources()
        var attempts = 0
        var closes = 0
        try {
            CameraRecovery.run(owner) { owned ->
                assertEquals(attempts, closes)
                attempts++
                owned.own { closes++ }
                throw CameraTransportException("test")
            }
        } catch (_: CameraTransportException) {}
        owner.close()
        assertEquals(3, attempts)
        assertEquals(3, closes)
    }

    @Test fun t617_cancellationAndNonTransportFailureNeverRestart() = runBlocking {
        for (cancel in listOf(false, true)) {
            val owner = CameraResources()
            var calls = 0
            var closes = 0
            val job = launch {
                try {
                    CameraRecovery.run(owner) { owned ->
                        calls++; owned.own { closes++ }
                        if (cancel) { currentCoroutineContext().cancel(); throw CameraTransportException("closed") }
                        error("permission or codec failure")
                    }
                } catch (_: Exception) {} finally { owner.close() }
            }
            job.join()
            assertEquals(1, calls); assertEquals(1, closes)
        }
    }

    @Test fun t617_stopDuringBackoffCannotOpenAnotherCamera() = runBlocking {
        val owner = CameraResources()
        val retired = CompletableDeferred<Unit>()
        var attempts = 0
        val job = launch {
            CameraRecovery.run(owner) { owned ->
                attempts++; owned.own { retired.complete(Unit) }
                throw CameraTransportException("test")
            }
        }
        retired.await(); owner.close(); job.cancelAndJoin()
        assertEquals(1, attempts)
    }
}
