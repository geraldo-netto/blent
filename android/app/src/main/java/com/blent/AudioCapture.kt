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
            status(if (microphone.aecEnabled) "Microphone sharing · speech AEC enabled" else "Microphone sharing · AEC unavailable or raw mode")
            val samples = ShortArray(480)
            while (!socket.isClosed) {
                microphone.read(samples)
                wire.send(sink, samples, android.os.SystemClock.elapsedRealtimeNanos() / 1000, preferences.gain, microphone.clockSample())
            }
        }
    }
}
