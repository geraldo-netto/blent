package com.blent

import android.Manifest
import android.media.AudioManager
import android.media.AudioRecord
import android.media.AudioRecordingConfiguration
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows
import org.robolectric.annotation.Config
import org.robolectric.annotation.Implementation
import org.robolectric.annotation.Implements
import org.robolectric.shadows.ShadowAudioManager
import org.robolectric.shadows.ShadowAudioRecord
import org.robolectric.shadows.ShadowSystemClock
import java.time.Duration
import kotlinx.coroutines.runBlocking

@Implements(AudioManager::class)
class RecordingHealthShadow : ShadowAudioManager() {
    companion object { var reads = 0; val queries = mutableListOf<Int>() }
    @Implementation override fun getActiveRecordingConfigurations(): List<AudioRecordingConfiguration> {
        queries.add(reads)
        return super.getActiveRecordingConfigurations()
    }
}

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], shadows = [RecordingHealthShadow::class])
class AudioMicrophonePollingTest {
    private val app get() = RuntimeEnvironment.getApplication()

    @Suppress("DEPRECATION")
    private fun capture(count: (Int) -> Int, verify: suspend (AudioMicrophone) -> Unit) = runBlocking {
        Shadows.shadowOf(app).grantPermissions(Manifest.permission.RECORD_AUDIO)
        RecordingHealthShadow.reads = 0
        RecordingHealthShadow.queries.clear()
        ShadowAudioRecord.setSource(object : ShadowAudioRecord.AudioRecordSource {
            override fun readInShortArray(array: ShortArray, offset: Int, size: Int, blocking: Boolean): Int =
                count(++RecordingHealthShadow.reads)
        })
        try {
            val endpoint = AudioEndpoint("a".repeat(64), 12345, 1, 1, 40, false)
            AudioMicrophone(app, endpoint, AudioPreferences(builtIn = false)).use { mic ->
                mic.start()
                verify(mic)
            }
        } finally { ShadowAudioRecord.clearSource() }
    }

    @Test fun t1573PartialReadsShareOneCompletedBlockHealthCheck() =
        capture({ 120 }) { mic ->
            mic.read(ShortArray(480))
            assertEquals(listOf(4), RecordingHealthShadow.queries)
        }

    @Test fun t1573EmptyReadsStillCheckHealthDuringStall() =
        capture({ attempt ->
            ShadowSystemClock.advanceBy(Duration.ofMillis(5))
            if (attempt < 5) 0 else 480
        }) { mic ->
            mic.read(ShortArray(480))
            assertEquals(listOf(2, 4, 5), RecordingHealthShadow.queries)
        }

    @Test fun t1573RevokedPartialOrEmptyReadsCannotContinue() {
        for (count in listOf(0, 120)) {
            capture({ Shadows.shadowOf(app).denyPermissions(Manifest.permission.RECORD_AUDIO); count }) { mic ->
                val error = runCatching { mic.read(ShortArray(480)) }.exceptionOrNull()
                assertEquals("Microphone permission revoked.", error?.message)
                assertEquals(1, RecordingHealthShadow.reads)
            }
        }
    }

    @Test fun t1573DeadRecordDuringPartialOrEmptyReadRejectsBlock() {
        for (first in listOf(0, 120)) {
            capture({ if (it == 1) first else AudioRecord.ERROR_DEAD_OBJECT }) { mic ->
                val error = runCatching { mic.read(ShortArray(480)) }.exceptionOrNull()
                assertEquals("Microphone disconnected (${AudioRecord.ERROR_DEAD_OBJECT}).", error?.message)
                assertEquals(2, RecordingHealthShadow.reads)
            }
        }
    }

    @Test fun t1573AndroidSilencingDuringPartialOrEmptyReadsRejectsBlock() {
        for (count in listOf(0, 120)) {
            var sessionId = 0
            capture({
                ShadowSystemClock.advanceBy(Duration.ofMillis(5))
                silence(sessionId)
                count
            }) { mic ->
                val record = org.robolectric.util.ReflectionHelpers.getField<AudioRecord>(mic, "record")
                sessionId = record.audioSessionId
                val error = runCatching { mic.read(ShortArray(480)) }.exceptionOrNull()
                assertEquals("Android silenced microphone capture.", error?.message)
                assertTrue(RecordingHealthShadow.reads in 1..2)
            }
        }
    }

    private fun silence(sessionId: Int) {
        val manager = Shadows.shadowOf(app.getSystemService(AudioManager::class.java))
        val config = manager.createActiveRecordingConfiguration(sessionId, 7, app.packageName)
        org.robolectric.util.ReflectionHelpers.setField(config, "mClientSilenced", true)
        manager.setActiveRecordingConfigurations(listOf(config), false)
    }

    @Test fun t1573StalledInputExpiresAt250Milliseconds() =
        capture({ ShadowSystemClock.advanceBy(Duration.ofMillis(50)); 0 }) { mic ->
            val error = runCatching { mic.read(ShortArray(480)) }.exceptionOrNull()
            assertEquals("Microphone stalled.", error?.message)
            assertEquals(5, RecordingHealthShadow.reads)
        }
}
