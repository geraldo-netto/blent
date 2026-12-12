package com.blent

import android.content.Context
import android.os.SystemClock
import java.net.Socket
import kotlinx.coroutines.*

/** Independent socket reader and bounded renderer. No IO on Android callbacks. */
internal class AudioPlayback(private val context: Context,
    private val dispatcher: CoroutineDispatcher = Dispatchers.IO,
    private val socketFactory: () -> Socket = { Socket() },
    private val open: (AudioEndpoint, AudioPreferences) -> SpeakerDevice = { endpoint, prefs -> AudioSpeaker.open(context, endpoint, prefs) }) {
    suspend fun run(endpoint: AudioEndpoint, preferences: AudioPreferences, connected: (Socket?) -> Unit,
        status: (String) -> Unit) = withContext(dispatcher) {
        withAudioSession(endpoint, socketFactory(), connected, { open(endpoint, preferences) },
            request = { wire.request(sink, 7, false) }) { player ->
            if (!socket.isClosed) {
                player.start()
                val queue = AudioPlaybackQueue(endpoint.bufferMs, SystemClock::elapsedRealtime)
                stream(socket, wire, source, player, queue, status)
            }
        }
    }
    private suspend fun stream(socket: Socket, wire: AudioWire, source: okio.BufferedSource,
        player: SpeakerDevice, queue: AudioPlaybackQueue, status: (String) -> Unit) = coroutineScope {
        val reader = launch(dispatcher) {
            try {
                while (isActive && !socket.isClosed) {
                    val block = wire.receive(source)
                    if (!player.paused) queue.offer(block)
                }
            } catch (error: Exception) {
                currentCoroutineContext().ensureActive()
                // AudioResources closes this socket for explicit Stop. A remote
                // reset leaves isClosed false; Okio deadlines throw a timeout.
                if (error is java.net.SocketException && socket.isClosed) return@launch
                throw error
            } finally { socket.close() }
        }
        val renderer = launch { render(socket, player, queue, status) }
        // A local socket-only Stop also wakes a renderer parked on focus.
        reader.invokeOnCompletion { renderer.cancel() }
        try {
            renderer.join()
            // A native timeout closes the socket before delivering its read
            // failure. Preserve that original reader through actual completion.
            reader.join()
        } finally { reader.cancel(); socket.close(); queue.clear() }
    }
    private suspend fun render(socket: Socket, player: SpeakerDevice, queue: AudioPlaybackQueue, status: (String) -> Unit) {
        val silence = ShortArray(960)
        var previous: Boolean? = null
        var reportAt = 0L
        while (currentCoroutineContext().isActive && !socket.isClosed) {
            val paused = player.paused
            val changed = previous != paused
            if (previous != null && changed) queue.clear()
            val now = SystemClock.elapsedRealtime()
            if (changed || now >= reportAt) {
                status(if (paused) "Speaker playback paused for another app." else "Speaker sharing · ${player.description()} · ${queue.driftDescription()}")
                reportAt = now + 1000
            }
            previous = paused
            if (paused) { queue.clear(); player.awaitReady() }
            else renderFrame(socket, player, queue, silence)
        }
    }
    private suspend fun renderFrame(socket: Socket, player: SpeakerDevice, queue: AudioPlaybackQueue, silence: ShortArray) {
        if (socket.isClosed) return
        queue.nativeClock(player.clockSample())
        val chunk = queue.poll() ?: PlaybackChunk(silence, SystemClock.elapsedRealtime(), false)
        if (player.write(chunk) != SpeakerWrite.Written) queue.clear()
    }
}
