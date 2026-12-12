package com.blent

import android.content.pm.ServiceInfo

internal const val AUDIO_RUN_EXTRA = "audio_run"
private const val STOP_AUDIO = "stop_audio"

class MicrophoneService : RunOwnedForegroundService(audioForegroundSpec(1, 718, 30, ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE))
class SpeakerService : RunOwnedForegroundService(audioForegroundSpec(2, 719, 29, ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK))

private fun audioForegroundSpec(direction: Int, id: Int, sdk: Int, type: Int): RunForegroundSpec {
    val label = audioLabel(direction)
    return RunForegroundSpec(
        runExtra = AUDIO_RUN_EXTRA,
        notification = RunForegroundNotification(id, "blent_$label", "Blent $label", "Blent $label sharing",
            "Your computer can use these audio devices", android.R.drawable.ic_btn_speak_now,
            RunForegroundStop(STOP_AUDIO, "Stop $label", label)),
        typedFromSdk = sdk,
        foregroundType = type,
        wakeTag = "Blent::Audio-$direction",
        promoteOnCreate = false,
        owns = { AudioOwner.owns(it, direction) },
        stopped = { AudioOwner.stopped(it, direction) },
    )
}
