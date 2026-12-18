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
        // An initially paused stream owns no pre-loss audio. Its first read
        // can already be waiting for data when focus is granted.
        val initiallyPaused = player.paused
        val reader = launch(dispatcher) {
            var epoch = queue.focusEpoch
            val admit = { !player.paused && queue.focusEpoch === epoch }
            try {
                while (isActive && !socket.isClosed) {
                    epoch = queue.focusEpoch
                    val block = wire.receive(source, admit)
                    if (block != null && !player.paused) queue.received(epoch, block)
                }
            } catch (error: Exception) {
                currentCoroutineContext().ensureActive()
                // AudioResources closes this socket for explicit Stop. A remote
                // reset leaves isClosed false; Okio deadlines throw a timeout.
                if (error is java.net.SocketException && socket.isClosed) return@launch
                throw error
            } finally { socket.close() }
        }
        val renderer = launch { render(socket, player, queue, initiallyPaused, status) }
        // A local socket-only Stop also wakes a renderer parked on focus.
        reader.invokeOnCompletion { renderer.cancel() }
        try {
            renderer.join()
            // A native timeout closes the socket before delivering its read
            // failure. Preserve that original reader through actual completion.
            reader.join()
        } finally { reader.cancel(); socket.close(); queue.clear() }
    }
    private suspend fun render(socket: Socket, player: SpeakerDevice, queue: AudioPlaybackQueue,
        initiallyPaused: Boolean, status: (String) -> Unit) {
        val silence = ShortArray(960)
        var mayHaveAudio = !initiallyPaused
        var reportAt = 0L
        while (currentCoroutineContext().isActive && !socket.isClosed) {
            if (player.paused) {
                if (mayHaveAudio) queue.pause()
                status("Speaker playback paused for another app.")
                player.awaitReady()
                reportAt = 0L
            } else {
                val now = SystemClock.elapsedRealtime()
                if (now >= reportAt) {
                    status("Speaker sharing · ${player.description()} · ${queue.driftDescription()}")
                    reportAt = now + 1000
                }
                renderFrame(socket, player, queue, silence)
            }
            // A second loss can already be pending when the first wait returns.
            mayHaveAudio = true
        }
    }
    private suspend fun renderFrame(socket: Socket, player: SpeakerDevice, queue: AudioPlaybackQueue, silence: ShortArray) {
        if (socket.isClosed) return
        queue.nativeClock(player.clockSample())
        val chunk = queue.poll()
        val result = if (chunk == null) {
            player.write(silence, SystemClock.elapsedRealtime(), false)
        } else {
            player.write(chunk.samples, chunk.at, chunk.discontinuity)
        }
        if (result != SpeakerWrite.Written) queue.clear()
    }
}
