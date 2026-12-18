package com.blent

import android.Manifest
import android.content.Context
import android.content.pm.PackageManager
import android.media.*
import android.media.audiofx.AcousticEchoCanceler
import kotlinx.coroutines.delay
import kotlinx.coroutines.ensureActive
import kotlin.coroutines.coroutineContext

internal interface MicrophoneDevice : AutoCloseable {
    val capabilities: Int
    val aecEnabled: Boolean
    val actualRoute: String?
    fun start()
    fun clockSample(): AudioClockSample? = null
    suspend fun read(output: ShortArray)
}

/** All construction, polling and retirement run on Dispatchers.IO. */
internal class AudioMicrophone(private val context: Context, private val endpoint: AudioEndpoint,
    preferences: AudioPreferences,
    private val routedDevice: (AudioRecord) -> AudioDeviceInfo? = AudioRecord::getRoutedDevice) : MicrophoneDevice {
    private val manager = context.getSystemService(AudioManager::class.java)
    private var record: AudioRecord? = null
    private val timestamp = AudioTimestamp()
    private var aec: AcousticEchoCanceler? = null
    private val route = AudioRoute()
    override val capabilities: Int
    override val aecEnabled get() = aec?.enabled == true
    override var actualRoute: String? = null
        private set
    init {
        val raw = manager.getProperty(AudioManager.PROPERTY_SUPPORT_AUDIO_SOURCE_UNPROCESSED) == "true"
        capabilities = 1 or (if (raw) 2 else 0) or 4
        require(endpoint.processing != 2 || raw) { "Raw microphone is unsupported on this tablet." }
        try { open(preferences.builtIn) } catch (error: Exception) { close(); throw error }
    }
    private fun open(builtIn: Boolean) {
        if (context.checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) {
            throw SecurityException("Microphone permission denied.")
        }
        val minimum = AudioRecord.getMinBufferSize(48000, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT)
        require(minimum > 0) { "48 kHz microphone unavailable." }
        val source = if (endpoint.processing == 1) MediaRecorder.AudioSource.VOICE_COMMUNICATION else MediaRecorder.AudioSource.UNPROCESSED
        val format = AudioFormat.Builder().setSampleRate(48000).setEncoding(AudioFormat.ENCODING_PCM_16BIT)
            .setChannelMask(AudioFormat.CHANNEL_IN_MONO).build()
        record = AudioRecord.Builder().setAudioSource(source).setAudioFormat(format)
            .setBufferSizeInBytes(maxOf(minimum, 3840)).build()
        check(record!!.state == AudioRecord.STATE_INITIALIZED) { "Microphone initialization failed." }
        if (builtIn) preferBuiltIn()
        if (endpoint.processing == 1) enableAec()
    }
    override fun clockSample(): AudioClockSample? {
        if (checkNotNull(record).getTimestamp(timestamp, AudioTimestamp.TIMEBASE_MONOTONIC) != AudioRecord.SUCCESS) return null
        return AudioClockSample(1, timestamp.framePosition, timestamp.nanoTime).takeIf { it.valid() }
    }
    override fun start() {
        record!!.startRecording()
        check(record!!.recordingState == AudioRecord.RECORDSTATE_RECORDING) { "Microphone did not start." }
    }
    private fun preferBuiltIn() {
        val input = manager.getDevices(AudioManager.GET_DEVICES_INPUTS).firstOrNull { it.type == AudioDeviceInfo.TYPE_BUILTIN_MIC }
        check(input != null && record!!.setPreferredDevice(input)) { "Built-in microphone route unavailable." }
    }
    private fun enableAec() {
        if (!AcousticEchoCanceler.isAvailable()) return
        aec = AcousticEchoCanceler.create(record!!.audioSessionId)
        aec?.enabled = true
    }
    override suspend fun read(output: ShortArray) {
        require(output.size == 480)
        val start = android.os.SystemClock.elapsedRealtime()
        val deadline = start + 250
        var nextHealth = start + 10
        var offset = 0
        while (offset < output.size) {
            coroutineContext.ensureActive()
            checkPermission()
            val count = record!!.read(output, offset, output.size - offset, AudioRecord.READ_NON_BLOCKING)
            check(count in 0..(output.size - offset)) { "Microphone disconnected ($count)." }
            val now = android.os.SystemClock.elapsedRealtime()
            check(now < deadline) { "Microphone stalled." }
            offset += count
            // Check every completed block, and keep observing the route and silencing during stalls.
            if (offset == output.size || now >= nextHealth) {
                healthy()
                nextHealth = now + 10
            }
            if (count == 0) delay(2)
        }
        checkPermission()
    }
    private fun checkPermission() {
        check(context.checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED) { "Microphone permission revoked." }
    }
    private fun healthy() {
        val native = checkNotNull(record)
        observeRoute(routedDevice(native))
        if (android.os.Build.VERSION.SDK_INT >= 29) {
            val config = manager.activeRecordingConfigurations.firstOrNull { it.clientAudioSessionId == native.audioSessionId }
            check(config?.isClientSilenced != true) { "Android silenced microphone capture." }
        }
    }
    private fun observeRoute(device: AudioDeviceInfo?) {
        try {
            route.observe(device?.id)
        } catch (error: IllegalStateException) {
            val observed = device?.inputLabel() ?: "unknown"
            throw IllegalStateException("Microphone route changed · actual: $observed. Start again on your computer.", error)
        }
        if (actualRoute == null && device != null) actualRoute = device.inputLabel()
    }
    private fun AudioDeviceInfo.inputLabel(): String = if (type == AudioDeviceInfo.TYPE_BUILTIN_MIC) {
        "built-in microphone"
    } else {
        productName.toString().ifBlank { "external microphone" }
    }
    override fun close() {
        val effect = aec; aec = null
        val native = record; record = null
        try { effect?.release() } finally {
            native?.let { try { it.stop() } finally { it.release() } }
        }
    }
}
