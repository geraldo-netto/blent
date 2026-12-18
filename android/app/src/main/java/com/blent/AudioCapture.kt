package com.blent

import android.content.Context
import java.net.Socket
import kotlinx.coroutines.*

/** The IO worker retires the device and returns any native-start socket borrow. */
internal class AudioCapture(private val context: Context,
    private val negotiate: (AudioWire, okio.BufferedSource) -> Unit = AudioWire::negotiate,
    private val open: (AudioEndpoint, AudioPreferences) -> MicrophoneDevice = { endpoint, prefs -> AudioMicrophone(context, endpoint, prefs) }) {
    suspend fun run(endpoint: AudioEndpoint, preferences: AudioPreferences, resources: AudioResources,
        status: (String) -> Unit) = withContext(Dispatchers.IO) {
        withAudioSession(endpoint, Socket(), resources::attach, { open(endpoint, preferences) },
            request = { microphone -> wire.request(sink, microphone.capabilities, microphone.aecEnabled) },
            negotiate = negotiate) { microphone ->
            if (!resources.startMicrophone(socket, microphone::start)) return@withAudioSession
            var observed = microphone.actualRoute
            status(captureStatus(preferences, microphone.aecEnabled, observed))
            val samples = ShortArray(480)
            while (!socket.isClosed) {
                microphone.read(samples)
                wire.send(sink, samples, android.os.SystemClock.elapsedRealtimeNanos() / 1000, preferences.gain, microphone.clockSample())
                val actual = microphone.actualRoute
                if (observed != actual) {
                    observed = actual
                    status(captureStatus(preferences, microphone.aecEnabled, actual))
                }
            }
        }
    }

    private fun captureStatus(preferences: AudioPreferences, aecEnabled: Boolean, actual: String?): String {
        val processing = if (aecEnabled) "speech AEC enabled" else "AEC unavailable or raw mode"
        val requested = if (preferences.builtIn) "built-in microphone" else "Android default"
        return "Microphone sharing · $processing · requested: $requested · actual: ${actual ?: "unknown"}"
    }
}
