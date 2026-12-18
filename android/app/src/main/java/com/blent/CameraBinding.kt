package com.blent

import kotlinx.coroutines.*
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update

/** Portable host-command, permission and resource ownership policy. */
internal class CameraBinding(
    private val rotation: () -> Int,
    private val requestPermission: () -> Unit,
    private val permission: () -> Boolean,
    private val createRun: (CameraEndpoint, CameraLens, () -> Int, (String) -> Unit) -> LifecycleRun,
    private val invitations: StateFlow<CameraEndpoint?>,
    private val scope: CoroutineScope,
    backgroundService: (String?) -> Unit,
    initialGeneration: Long = 0,
) {
    private val mutableState = kotlinx.coroutines.flow.MutableStateFlow(CameraLifecycleState())
    val state = mutableState.asStateFlow()
    var endpoint: CameraEndpoint?
        get() = mutableState.value.endpoint
        private set(value) { mutableState.update { it.copy(endpoint = value) } }
    var selected: CameraLens?
        get() = mutableState.value.selected
        private set(value) { mutableState.update { it.copy(selected = value, adbRevision = null) } }
    var status: String
        get() = mutableState.value.status
        private set(value) { mutableState.update { it.copy(status = value) } }
    private val source = CameraCaptureSource()
    private var active = false
    private var requestedRotation: Int? = null
    private var pending: CameraCapturePermission? = null
    val permissionPending: CameraCapturePermission? get() = pending
    private var observer: Job? = null
    private val runs = MediaRunLane(scope, initialGeneration, "Camera", backgroundService) { status = it }

    fun start() {
        if (active) return
        active = true
        source.target?.endpoint?.requestedLens?.let { if (selected == null) choose(it) }
        if (observer?.isActive == true) return
        observer = scope.launch {
            invitations.collect { value ->
                source.invitation(value)
                if (source.target == null && endpoint != source.endpoint) applyHost(source.endpoint)
            }
        }
    }

    /** Selected external ownership is explicit; ADB remains a separate source. */
    fun useTarget(value: CameraCaptureTarget?) {
        val previous = source.target
        if (!source.target(value)) return
        runs.stopTarget(previous?.authority)
        applyHost(source.endpoint)
    }

    private fun applyHost(value: CameraEndpoint?) {
        stopCapture()
        endpoint = value
        pending = null
        status = if (value == null) "Start camera sharing on your computer." else "Camera sharing is off."
        val lens = value?.requestedLens
        if (lens != null && source.startOnSelection) choose(lens) else background(false)
    }

    fun choose(lens: CameraLens?) {
        stopCapture()
        pending = null
        status = idleStatus()
        if (lens == null) { runs.stopTarget(source.target?.authority); background(false); return }
        if (!active && !runs.backgroundRunning) return
        val host = endpoint ?: return
        if (!active && !host.background) { background(false); return }
        if (!allowCapture(host, lens)) return
        try {
            val revision = runs.acquire()
            background(host.background)
            launch(host, lens, revision)
        } catch (error: Exception) {
            runs.revoke()
            selected = null
            reportWorker(source.target?.consentOwner, error.message ?: "Camera background service unavailable.", ongoing = false)
            runs.stopTarget(source.target?.authority)
            background(false)
        }
    }

    fun stopAdb(revision: Long) {
        if (state.value.adbRevision == revision) choose(null)
    }

    /** Serialized with selection on the media UI dispatcher; never starts an idle camera. */
    fun rotationChanged() {
        val lens = selected ?: return
        val angle = rotation()
        if (angle !in 0..3 || angle == requestedRotation) return
        choose(lens)
    }

    fun hasPermission(): Boolean = permission()

    /** Fresh SDK permission, independent of a new invitation or SDK callback. */
    fun permissionChanged() {
        if (selected == null || hasPermission()) return
        pending = null
        runs.stopTarget(source.target?.authority)
        stopCapture()
        background(false)
        status = "Camera permission unavailable."
    }

    private fun allowCapture(host: CameraEndpoint, lens: CameraLens): Boolean {
        if (!runs.generationAvailable) {
            status = "Camera generations exhausted"
            runs.stopTarget(source.target?.authority)
            background(false)
            return false
        }
        if (hasPermission()) return true
        if (source.target != null) {
            // External offers obtain permission before admission. Permission loss
            // after admission closes that original target, never a legacy prompt.
            runs.stopTarget(source.target?.authority)
            status = "Camera permission unavailable."
            // Rotation already cleared selection, so permissionChanged cannot
            // retire the existing foreground service on this path.
            background(false)
            return false
        }
        background(false)
        if (!active) { status = "Open Blent on the tablet to allow camera access."; return false }
        pending = CameraCapturePermission(host, lens)
        requestPermission()
        return false
    }

    fun permissionResult(granted: Boolean, original: CameraCapturePermission? = pending) {
        if (pending !== original) return
        val request = original
        pending = null
        if (!active || request == null) return
        if (!granted) { status = "Camera permission denied."; return }
        if (request.endpoint != endpoint) { status = "Computer connection changed; select camera again."; return }
        choose(request.lens)
    }

    private fun launch(host: CameraEndpoint, lens: CameraLens, revision: Long) {
        runs.checkCurrent(revision)
        val angle = rotation()
        require(angle in 0..3) { "Invalid display rotation" }
        requestedRotation = angle
        mutableState.update { it.copy(selected = lens, adbRevision = revision.takeIf { source.target == null }) }
        val target = source.target
        val consentOwner = target?.consentOwner
        reportWorker(consentOwner, "${lens.label} camera selected.")
        val authority = target?.authority
        runs.withClaim(authority) { claim ->
            runs.checkCurrent(revision)
            runs.replace(revision, claim, ::hasPermission, { report -> createRun(host, lens, { angle }, report) },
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
        if (failure != null) reportWorker(owner, failure.message ?: "Camera sharing failed.", ongoing = false)
        else if (owner != null) reportWorker(owner, "Camera worker ended.", ongoing = false)
        runs.stopTarget(authority)
        selected = null
        background(false)
    }

    private fun idleStatus(): String = runs.cleanupStatus("Native cleanup incomplete", includeBackground = false)
        ?: "Camera sharing is off."

    private fun stopCapture() {
        runs.revoke()
        mutableState.update { state -> state.copy(usbWorker = state.usbWorker?.stopRequested()) }
        runs.stopResources()
        requestedRotation = null
        selected = null
    }

    private fun background(enabled: Boolean) {
        if (runs.backgroundRunning == enabled) return
        if (enabled) runs.startBackground() else runs.stopBackground()
    }

    fun stop() {
        active = false
        pending = null
        if (runs.backgroundRunning && selected != null && hasPermission()) return
        shutdown()
    }

    fun ownsBackground(run: String?): Boolean = runs.ownsBackground(run)

    fun backgroundStopped(run: String?) {
        if (ownsBackground(run)) shutdown()
    }

    fun shutdown() {
        active = false
        observer?.cancel()
        observer = null
        pending = null
        runs.stopTarget(source.target?.authority)
        source.target(null)
        stopCapture()
        endpoint = null
        status = idleStatus()
        background(false)
    }
}
