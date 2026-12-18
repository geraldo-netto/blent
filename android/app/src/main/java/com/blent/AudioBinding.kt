package com.blent

import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update

/** Portable consent/admission/retirement policy. Platform adapters supply runs. */
internal class AudioBinding(
    initial: AudioPreferences,
    private val requestPermission: () -> Unit,
    private val permission: () -> Boolean,
    private val createRun: (AudioEndpoint, AudioPreferences, (String) -> Unit) -> LifecycleRun,
    private val invitations: MutableStateFlow<AudioEndpoint?>,
    private val scope: CoroutineScope,
    service: (String?) -> Unit,
    val direction: Int,
    private val save: (AudioPreferences) -> Unit,
    initialGeneration: Long = 0,
) {
    init { require(initial.valid(direction)) { "Invalid initial audio direction/preferences" } }
    private var target: AudioConsumerTarget? = null
    private var targetStarted = false
    val label = audioLabel(direction)
    private val mutableState = MutableStateFlow(AudioLifecycleState(initial, "Start $label on your computer."))
    val state = mutableState.asStateFlow()
    var preferences: AudioPreferences
        get() = mutableState.value.preferences
        private set(value) { mutableState.update { it.copy(preferences = value) } }
    var status: String
        get() = mutableState.value.status
        private set(value) { mutableState.update { it.copy(status = value) } }
    var sharing: Boolean
        get() = mutableState.value.sharing
        private set(value) { mutableState.update { it.copy(sharing = value, adbRevision = null) } }
    var permissionPending: AudioCapturePermission? = null
        private set
    var pending: AudioEndpoint?
        get() = mutableState.value.pending
        private set(value) {
            permissionPending = value?.let { AudioCapturePermission(it) }
            mutableState.update { it.copy(pending = value) }
        }
    private var visible = false
    private var observer: Job? = null
    private val runs = MediaRunLane(scope, initialGeneration, "Audio", service) { status = it }

    fun hasPermission(): Boolean = permission()

    fun start() {
        visible = true
        target?.let { if (!targetStarted) startTarget(it) }
        if (observer?.isActive == true) return
        observer = scope.launch {
            invitations.collect { endpoint ->
                if (endpoint != null) {
                    invitations.value = null
                    if (target == null) invite(endpoint)
                }
            }
        }
    }
    /** Selected external ownership remains explicit until withdrawal. ADB uses
     * its existing one-shot invitations; it cannot replace or revive this target. */
    fun useTarget(value: AudioConsumerTarget?) {
        require(value == null || value.endpoint.direction == direction) { "Audio target direction mismatch" }
        if (target === value) return
        stopSharing()
        target = value
        targetStarted = false
        if (value != null) startTarget(value)
    }
    private fun startTarget(value: AudioConsumerTarget) {
        if (!visible || targetStarted) return
        targetStarted = true
        try {
            check(runs.generationAvailable) { "Audio generations exhausted" }
            check(permission()) { "Audio permission unavailable" }
            launch(preferences.effective(value.endpoint), value)
        } catch (error: Exception) {
            stopSharing()
            reportWorker(value.consentOwner, error.message ?: "Audio unavailable.", ongoing = false)
        }
    }
    private fun invite(endpoint: AudioEndpoint) {
        stopSharing()
        if (!visible) return
        if (!endpoint.valid() || endpoint.direction != direction) { status = "Invalid audio request."; return }
        if (!runs.generationAvailable) { status = "Audio generations exhausted"; return }
        pending = endpoint
        if (!permission()) { requestPermission(); return }
        accept()
    }
    fun permissionResult(granted: Boolean, original: AudioCapturePermission?) {
        if (!visible || original == null || permissionPending !== original) return
        if (!granted) { pending = null; status = "Microphone permission denied."; return }
        accept()
    }
    fun accept() {
        val requested = pending ?: return
        if (!visible || target != null || !permission()) return
        try {
            val endpoint = preferences.effective(requested)
            pending = null
            launch(endpoint, null)
        } catch (error: Exception) { stopSharing(); status = error.message ?: "Audio unavailable." }
    }
    private fun launch(endpoint: AudioEndpoint, owner: AudioConsumerTarget?) {
        val revision = runs.acquire()
        val authority = owner?.authority
        runs.withClaim(authority) { claim ->
            runs.checkCurrent(revision)
            val settings = preferences
            if (endpoint.background) runs.startBackground()
            runs.checkCurrent(revision)
            mutableState.update { it.copy(sharing = true, adbRevision = revision.takeIf { owner == null }) }
            val consentOwner = owner?.consentOwner
            reportWorker(consentOwner, "Starting $label…")
            runs.replace(revision, claim, permission, { report -> createRun(endpoint, settings, report) },
                { text -> reportWorker(consentOwner, text) }) { failure ->
                finishWorker(consentOwner, authority, failure)
            }
        }
    }

    private fun reportWorker(owner: Any?, text: String, ongoing: Boolean = true) {
        val worker = owner?.let { MediaWorkerStatus(it, text, ongoing) }
        mutableState.update { state -> state.copy(status = text, usbWorker = worker ?: state.usbWorker) }
    }

    private fun finishWorker(owner: Any?, authority: MediaConsumerAuthority?, failure: Exception?) {
        if (failure != null || owner != null) reportWorker(owner, failure?.message ?: "Audio worker ended.", ongoing = false)
        runs.stopTarget(authority)
        sharing = false
        runs.stopBackground()
    }

    fun stopAdb(revision: Long) {
        if (state.value.adbRevision == revision) stopSharing()
    }

    fun stopSharing() {
        runs.revoke()
        mutableState.update { state -> state.copy(usbWorker = state.usbWorker?.stopRequested()) }
        pending = null
        targetStarted = true
        runs.stopTarget(target?.authority)
        runs.stopResources()
        sharing = false
        runs.stopBackground()
        status = runs.cleanupStatus("Cleanup incomplete", includeBackground = true)
            ?: "${label.replaceFirstChar { it.uppercase() }} sharing is off. Start again on your computer."
    }
    fun configure(value: AudioPreferences) {
        require(value.valid(direction))
        if (value == preferences) return
        stopSharing()
        save(value)
        preferences = value
    }
    fun stop() {
        visible = false
        observer?.cancel(); observer = null
        pending = null
        if (!runs.backgroundRunning) stopSharing()
    }
    fun ownsBackground(run: String?): Boolean = runs.ownsBackground(run)
    fun backgroundStopped(run: String?) { if (ownsBackground(run)) stopSharing() }
    fun shutdown() {
        stop(); stopSharing(); target = null; scope.cancel()
    }
}
