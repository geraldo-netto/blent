package com.blent

import android.content.Intent
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.*
import org.robolectric.annotation.Config
import org.robolectric.Shadows.shadowOf
import org.robolectric.util.ReflectionHelpers

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [27, 29, 30, 34])
class AudioServiceTest {
    @Test fun t718_notificationStopCannotRetireReplacement() {
        checkService(1)
    }
    @Test fun t719_speakerNotificationStopCannotRetireReplacementOrMicrophone() {
        checkService(2)
    }
    private fun checkService(direction: Int) {
        val app = RuntimeEnvironment.getApplication()
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
        val invitations = MutableStateFlow<AudioEndpoint?>(null)
        val runs = mutableListOf<String?>()
        AudioOwner.reset()
        val binding = AudioBinding(AudioPreferences(), {}, { true },
            { _, _, _ -> WaitingAudioRun() }, invitations, scope, { runs.add(it) }, direction, {})
        val field = if (direction == 1) "microphone" else "speakers"
        ReflectionHelpers.setStaticField(AudioOwner::class.java, field, binding)
        binding.configure(AudioPreferences(background = true)); binding.start()
        val endpoint = AudioEndpoint("a".repeat(64), 12345, direction, 1, 40, true)
        invitations.value = endpoint
        val service = Robolectric.buildService(if (direction == 1) MicrophoneService::class.java else SpeakerService::class.java).create()
        try {
            assertNull("T2205 audio must wait for original start delivery", shadowOf(service.get()).lastForegroundNotification)
            val old = runs.last()
            service.get().onStartCommand(Intent().putExtra("audio_run", old), 0, 1)
            val oldStop = assertNotification(service.get(), direction, old)
            val wake = org.robolectric.shadows.ShadowPowerManager.getLatestWakeLock()
            assertEquals("Blent::Audio-$direction", shadowOf(wake).tag)
            assertTrue(wake.isHeld)
            if (android.os.Build.VERSION.SDK_INT >= 29) {
                val expected = when {
                    direction == 2 -> android.content.pm.ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK
                    android.os.Build.VERSION.SDK_INT >= 30 -> android.content.pm.ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE
                    else -> 0
                }
                assertEquals("T731 service type must match direction and API", expected, service.get().foregroundServiceType)
            }
            assertNull(service.get().onBind(Intent()))
            invitations.value = endpoint.copy(port = 12346)
            val current = runs.last()
            service.get().onStartCommand(Intent().putExtra("audio_run", current), 0, 2)
            val currentStop = assertNotification(service.get(), direction, current)
            service.get().onStartCommand(oldStop, 0, 3)
            assertTrue("T718 stale notification stopped replacement", binding.sharing)
            for (invalid in listOf(null, Intent(), Intent().putExtra("audio_run", "unknown"))) {
                service.get().onStartCommand(invalid, 0, 4); assertTrue(binding.sharing)
            }
            service.get().onStartCommand(currentStop, 0, 5)
            assertFalse(binding.sharing)
            service.get().onDestroy()
            assertFalse(wake.isHeld)
        } finally { AudioOwner.reset(); service.destroy(); scope.cancel() }
    }
    private fun assertNotification(service: android.app.Service, direction: Int, run: String?): Intent {
        val label = if (direction == 1) "microphone" else "speakers"
        val shadow = shadowOf(service)
        assertEquals(717 + direction, shadow.lastForegroundNotificationId)
        val notice = shadow.lastForegroundNotification
        assertEquals("blent_$label", notice.channelId)
        assertEquals(MainActivity::class.java.name, shadowOf(notice.contentIntent).savedIntent.component?.className)
        val stop = notice.actions.single()
        assertEquals("Stop $label", stop.title.toString())
        return shadowOf(stop.actionIntent).savedIntent.also { intent ->
            assertEquals("stop_audio", intent.action)
            assertEquals("blent://$label/$run", intent.dataString)
            assertEquals(run, intent.getStringExtra("audio_run"))
        }
    }
}
