package com.blent

import com.blent.activity.DisplayActivityState
import com.blent.activity.DisplayActivityUpdate
import com.blent.activity.desired
import android.os.Handler
import android.os.Looper
import android.util.Log
import androidx.compose.runtime.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.flowOf

/** Read-only stream observations for Compose; owning a view never starts video. */
internal class StreamPresentation(private val receiver: DisplaySession<android.view.SurfaceView>?, control: ControlSession?, touchCapture: TouchCapture?) {
    var connected by mutableStateOf(false); private set
    // Observation inputs are Float; retain boxed signed-zero/NaN equality.
    var fps by mutableStateOf(0f); private set
    var mbps by mutableStateOf(0f); private set
    val decoderStartup = receiver?.startupStatus ?: MutableStateFlow<String?>(null)
    val decoderRetirement = receiver?.retirementStatus ?: MutableStateFlow<String?>(null)
    val decoderDiagnostics = receiver?.decoderDiagnostics ?: MutableStateFlow(DecoderDiagnostics())
    val connectionState = control?.connectionState ?: MutableStateFlow(ControlConnection())
    val controlConnected: StateFlow<Boolean> = control?.controlConnected ?: MutableStateFlow(false)
    val displayActivity = control?.displayActivityHints ?: flowOf(null)
    val calibrating = control?.calibrating ?: MutableStateFlow(false)
    val directInput = touchCapture?.directInput ?: MutableStateFlow<DirectControlsState?>(null)
    init {
        val ui = Handler(Looper.getMainLooper())
        // Always enqueue, preserving worker/UI callback ordering (T300/T329).
        receiver?.observeConnection(
            { ui.post { connected = true } }, { ui.post { connected = false } },
        )
    }
    fun sample() { fps = receiver?.getFps() ?: 0f; mbps = receiver?.getMbps() ?: 0f }
}

internal data class SettingsValues(
    val bitrateKbps: Int = Prefs.DEFAULT_BITRATE_KBPS,
    val fps: Int = Prefs.DEFAULT_FPS,
    val brightness: Int = Prefs.DEFAULT_BRIGHTNESS_PERCENT,
    val refreshRate: Float = Prefs.DEFAULT_DISPLAY_REFRESH_RATE,
    val orientation: Int = Prefs.ORIENTATION_AUTO,
    val showStats: Boolean = false,
    val checkUpdates: Boolean = true,
    val batterySaver: Boolean = false,
    val streamError: String? = null,
    val smoothVideo: Boolean = DEFAULT_SMOOTH_VIDEO,
    val controlQueueBytes: Int = ControlCapacity.DEFAULT,
    val streamOverrides: StreamOverrides = StreamOverrides(),
) {
    companion object {
        fun read(prefs: Prefs): SettingsValues {
            val overrides = prefs.streamOverrides
            return SettingsValues(overrides.bitrateKbps ?: Prefs.DEFAULT_BITRATE_KBPS,
                overrides.fps ?: Prefs.DEFAULT_FPS, prefs.brightnessPercent, prefs.displayRefreshRate,
                prefs.orientation, prefs.showStats, prefs.checkUpdates, prefs.batterySaver,
                smoothVideo = prefs.smoothVideo, controlQueueBytes = prefs.controlQueueBytes, streamOverrides = overrides)
        }
    }
}

internal sealed interface SettingsEvent {
    data class Stream(val bitrate: Int?, val fps: Int?) : SettingsEvent
    data object ClearStreamOverrides : SettingsEvent
    data class Mode(val penOnly: Boolean) : SettingsEvent
    data class Orientation(val value: Int) : SettingsEvent
    data class Brightness(val value: Int) : SettingsEvent
    data class SmoothVideo(val value: Boolean) : SettingsEvent
    data class RefreshRate(val value: Float) : SettingsEvent
    data class ShowStats(val value: Boolean) : SettingsEvent
    data class BatterySaver(val value: Boolean) : SettingsEvent
    data class CheckUpdates(val value: Boolean) : SettingsEvent
    data class ControlQueue(val bytes: Int) : SettingsEvent
}

/** One owner per Activity instance. Rendering observes state and emits events. */
internal class SessionCoordinator(
    private val prefs: Prefs,
    private val dispatchUi: (() -> Unit) -> Unit,
    private var videoReceiver: DisplaySession<android.view.SurfaceView>? = VideoReceiver(),
    tablet: TabletControl? = TabletControl(),
    releaseChecks: ReleaseChecks = UpdateCheck.requests,
    routeSequence: DisplayRouteSequence = DisplayRouteSequence(),
) : DisplayRouteTarget {
    var penOnlyMode by mutableStateOf(false); private set
    var showThanks by mutableStateOf(false); private set
    var updateAvailable by mutableStateOf<String?>(null); private set
    var settings by mutableStateOf(SettingsValues.read(prefs)); private set
    private val updates = ReleaseCheckOwner(releaseChecks, { prefs.checkUpdates }, dispatchUi) { updateAvailable = it }
    private var appliedActivity by mutableStateOf<DisplayActivityUpdate?>(null)
    private var modeSource by mutableStateOf<Any?>(null)
    private val activityDelivery = DisplayActivityDelivery(dispatchUi, ::applyDisplayActivity) { failure ->
        Log.w("Blent", "Display activity UI unavailable", failure)
    }
    private var started by mutableStateOf(false)
    private var stopTokenObservation: (() -> Unit)? = null
    private var decoderAvailable by mutableStateOf(true)
    private val touchCapture = tablet?.input
    private val control = tablet?.control
    val presentation = StreamPresentation(videoReceiver, control, touchCapture)

    private data class WakeLocal(
        val saver: Boolean, val video: Boolean, val pen: Boolean, val foreground: Boolean,
        val applied: DisplayActivityUpdate?, val mode: Any?, val decoder: Boolean,
    )
    private fun wakeLocal() = WakeLocal(settings.batterySaver, presentation.connected, penOnlyMode,
        started, appliedActivity, modeSource, decoderAvailable)
    fun powerDemandNow() = powerFor(wakeLocal(), presentation.connectionState.value)
    fun powerDemandUpdates() = combine(
        snapshotFlow { wakeLocal() }, presentation.connectionState,
        control?.displayActivityHints ?: flowOf(null),
    ) { local, connection, _ -> powerFor(local, connection) }.distinctUntilChanged()

    private fun powerFor(local: WakeLocal, connection: ControlConnection): DisplayPowerDemand {
        val source = control?.displayActivityView
        val update = source?.update
        val state = DisplayWakeSnapshot(local.foreground, connection.authenticated, metadataCurrent(local, update), update).wakeState()
        val permit = if (source == null || update == null) FixedDisplayPowerPermit else ActivityPowerPermit(source, update)
        return DisplayPowerDemand(powerValues(local, connection, state), permit)
    }
    private fun metadataCurrent(local: WakeLocal, update: DisplayActivityUpdate?): Boolean =
        update != null && local.applied === update && local.mode === update.source && (local.pen || local.decoder)
    private fun powerValues(local: WakeLocal, connection: ControlConnection, state: DisplayWakeState) =
        StreamingPower(local.saver, connection.authenticated && (local.video || local.pen), connection.transport, state)

    private val routeSelector = DisplayRouteSelector(
        prefs, control, { videoReceiver }, routeSequence, { started }, ::connectControl,
        ::restartRouteVideo, ::resetRouteVideo, { settings = settings.copy(streamError = it) },
    )

    init {
        routeSelector.clearInitialExternalRoutes()
        control?.setQueueBudget(prefs.controlQueueBytes)
        applyToken(false)
        connectStreamCallbacks()
    }

    fun handle(event: SettingsEvent) {
        when (event) {
            is SettingsEvent.Stream -> requestStreamSettings(event)
            SettingsEvent.ClearStreamOverrides -> clearStreamOverrides()
            is SettingsEvent.Mode -> control?.sendMode(event.penOnly)
            is SettingsEvent.CheckUpdates -> {
                prefs.checkUpdates = event.value
                updates.preferenceChanged()
            }
            else -> localPreference(event)
        }
        settings = SettingsValues.read(prefs).copy(bitrateKbps = settings.bitrateKbps, fps = settings.fps, streamError = settings.streamError)
    }

    private fun localPreference(event: SettingsEvent) {
        when (event) {
            is SettingsEvent.Orientation -> prefs.orientation = event.value
            is SettingsEvent.Brightness -> prefs.brightnessPercent = event.value
            is SettingsEvent.SmoothVideo -> {
                prefs.smoothVideo = event.value
                videoReceiver?.smoothVideo = event.value
            }
            is SettingsEvent.RefreshRate -> prefs.displayRefreshRate = event.value
            is SettingsEvent.ShowStats -> prefs.showStats = event.value
            is SettingsEvent.BatterySaver -> prefs.batterySaver = event.value
            is SettingsEvent.ControlQueue -> {
                prefs.controlQueueBytes = event.bytes
                control?.setQueueBudget(prefs.controlQueueBytes)
            }
            else -> Unit
        }
    }

    private fun requestStreamSettings(event: SettingsEvent.Stream) {
        if (!displayAllowed()) videoReceiver?.stop()
        val retained = applyStreamSettings(prefs, control, videoReceiver, event.bitrate, event.fps)
        settings = settings.copy(bitrateKbps = retained.bitrateKbps ?: settings.bitrateKbps,
            fps = retained.fps ?: settings.fps, streamError = null)
    }

    private fun clearStreamOverrides() {
        prefs.streamOverrides = StreamOverrides()
        control?.clearConfig()
        val observed = control?.hostSettings?.value
        if (observed != null) showHostSettings(observed, restoreDecoderHint = true)
        settings = settings.copy(streamError = null)
    }

    private fun showHostSettings(observed: HostSettingsObservation, restoreDecoderHint: Boolean = false) {
        val session = control ?: return
        if (!session.isCurrentConnection(observed.source)) return
        if (session.hostSettings.value !== observed) return
        settings = settings.copy(bitrateKbps = observed.values.bitrateKbps, fps = observed.values.fps)
        if (restoreDecoderHint) configureVideo { it.streamFps = observed.values.fps }
    }

    fun dismissThanks() { showThanks = false }
    @Composable fun InputControls() { DirectInputControls(touchCapture) }
    fun surfaceReady(view: android.view.SurfaceView) {
        videoReceiver?.setSurface(view)
        touchCapture?.setSurfaceView(view)
    }
    fun surfaceDestroyed() { videoReceiver?.onSurfaceDestroyed() }
    fun hover(event: android.view.MotionEvent, width: Int, height: Int): Boolean =
        width > 0 && height > 0 && touchCapture?.handleHoverEvent(event, width, height) == true

    fun nativeResolution(width: Int, height: Int, widthMm: Int, heightMm: Int) {
        control?.setNativeResolution(width, height, widthMm, heightMm)
    }

    fun start() {
        applyToken(restart = false)
        started = true
        activityDelivery.start()
        updates.start()
        stopTokenObservation?.invoke()
        stopTokenObservation = prefs.observeHostToken { if (started) applyToken(restart = true) }
        connectControl()
    }
    private fun connectControl() {
        control?.connect()
        val overrides = prefs.streamOverrides
        control?.sendConfig(overrides.bitrateKbps, overrides.fps)
    }
    fun stop() {
        started = false
        activityDelivery.stop()
        appliedActivity = null
        modeSource = null
        updates.stop()
        stopTokenObservation?.invoke()
        stopTokenObservation = null
        videoReceiver?.stop()
        control?.disconnect()
    }
    fun checkUpdate(currentVersion: () -> String) {
        updates.check(currentVersion())
    }

    private fun connectStreamCallbacks() {
        control?.onDisplayActivityKnown = { update -> activityDelivery.submit(update) }
        // Close the host's latency measurement loop: every acknowledged frame
        // lets the host time encoded-packet readiness to receipt of the
        // render acknowledgement, including the return message path.
        videoReceiver?.onFrameRendered = { receipt ->
            control?.sendRendered(receipt)
            // First frame ever on screen: say thanks once, then never again.
            if (!prefs.thankedOnce) {
                prefs.thankedOnce = true
                dispatchUi { showThanks = true }
            }
        }
        videoReceiver?.smoothVideo = settings.smoothVideo
        videoReceiver?.streamFps = settings.fps
        connectSettingsCallbacks()
        connectFormatCallbacks()
        control?.onModeKnown = { penOnly ->
            withCurrentControl {
                penOnlyMode = penOnly
                modeSource = control?.displayActivityUpdate?.source
                reconcileDisplay()
            }
        }

    }

    private fun connectFormatCallbacks() {
        control?.onStreamFormat = { format ->
            val observed = control?.hostSettings?.value
            withCurrentControl {
                if (observed != null) showHostSettings(observed)
                decoderAvailable = format != null
                configureVideo { if (format != null) it.setStreamFormat(format) }
            }
        }
    }

    private fun connectSettingsCallbacks() {
        control?.onSettingsRejected = { rejected ->
            withCurrentControl {
                if (control?.isCurrentSettings(rejected.requestSnapshot) == true) {
                    restoreStreamSettings(rejected)
                }
            }
        }
    }

    private fun restoreStreamSettings(rejected: RejectedStreamSettings) {
        prefs.streamOverrides = rejected.overrides
        configureVideo { it.streamFps = rejected.fps }
        settings = SettingsValues.read(prefs).copy(bitrateKbps = rejected.bitrate, fps = rejected.fps,
            streamError = rejected.reason)
    }

    private fun applyDisplayActivity(update: DisplayActivityUpdate) {
        val source = control ?: return
        if (!started || source.displayActivityUpdate !== update) return
        val previous = appliedActivity
        if (previous?.source !== update.source || interrupted(previous, update)) videoReceiver?.stop()
        appliedActivity = update
        reconcileDisplay()
    }
    private fun interrupted(previous: DisplayActivityUpdate?, next: DisplayActivityUpdate): Boolean {
        val old = (previous?.state as? DisplayActivityState.Observed)?.signal
        val current = (next.state as? DisplayActivityState.Observed)?.signal
        return old?.stopped != current?.stopped
    }
    private fun currentActivity(): DisplayActivityUpdate? {
        val source = control ?: return null
        val update = appliedActivity ?: return null
        if (source.displayActivityUpdate !== update || !source.connectionState.value.authenticated) return null
        return update
    }
    private fun displayAllowed(): Boolean = started && !penOnlyMode && decoderAvailable && currentActivity().let {
        it != null && modeSource === it.source && it.state.desired
    }
    private fun reconcileDisplay() {
        if (displayAllowed()) videoReceiver?.start() else videoReceiver?.stop()
    }
    private fun configureVideo(change: (DisplaySession<android.view.SurfaceView>) -> Unit) {
        val receiver = videoReceiver ?: return
        if (!displayAllowed()) receiver.stop()
        change(receiver)
        reconcileDisplay()
    }

    // A greeting can already be queued on the UI thread when onStop or a
    // token change retires its socket. Validate again when the action runs.
    private fun withCurrentControl(action: () -> Unit) {
        val source = control ?: return
        val original = source.connectionSnapshot
        dispatchUi {
            if (started && source.isCurrentConnection(original)) action()
        }
    }

    private fun restartRouteVideo() {
        if (!penOnlyMode && decoderAvailable) {
            videoReceiver?.stop()
            reconcileDisplay()
        }
    }

    private fun resetRouteVideo() {
        decoderAvailable = true
    }

    fun applyToken(restart: Boolean) = routeSelector.applyToken(restart)

    override fun selectDisplay(endpoint: DisplayEndpoint?) = routeSelector.selectDisplay(endpoint)

}

internal fun applyStreamSettings(prefs: Prefs?, control: ControlSession?, videoReceiver: DisplaySession<android.view.SurfaceView>?, bitrateKbps: Int?, newFps: Int?): StreamOverrides {
    val change = StreamOverrides(bitrateKbps, newFps)
    if (change.empty) return prefs?.streamOverrides ?: change
    val retained = control?.sendConfig(bitrateKbps, newFps) ?: prefs?.streamOverrides?.merge(change) ?: change
    prefs?.streamOverrides = retained
    retained.fps?.let { videoReceiver?.streamFps = it }
    return retained
}
