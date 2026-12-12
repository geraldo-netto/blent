package com.blent

/** One Activity attachment drives both directions. Only the microphone requests
 * Android permission. Speaker consent still follows its own publication. */
internal fun audioActivityOwner(
    microphone: AudioBinding,
    speakers: AudioBinding,
    prompts: LocalPermissionPrompts,
    microphoneConsent: MediaConsentPolicy<AudioAccessOffer>,
    speakerConsent: MediaConsentPolicy<AudioAccessOffer>,
) = MediaActivityOwner("Audio", prompts, microphone::permissionPending, microphone::permissionResult,
    start = {
        microphoneConsent.permissionChanged()
        speakerConsent.permissionChanged()
        microphoneConsent.foreground(true)
        speakerConsent.foreground(true)
        microphone.start()
        speakers.start()
    },
    stop = {
        microphoneConsent.foreground(false)
        speakerConsent.foreground(false)
        microphone.stop()
        speakers.stop()
    },
    retire = {
        microphoneConsent.clear()
        speakerConsent.clear()
        prompts.clear()
        microphone.shutdown()
        speakers.shutdown()
    },
)
