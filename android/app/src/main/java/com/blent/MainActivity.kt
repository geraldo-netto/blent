package com.blent

import android.content.Intent
import android.hardware.usb.UsbManager
import com.blent.connection.*
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.runtime.collectAsState
import kotlin.math.roundToInt
import androidx.lifecycle.lifecycleScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import kotlinx.coroutines.flow.combine

class MainActivity : ComponentActivity() {
    internal lateinit var connection: ConnectionBinding; private set
    internal lateinit var savedComputers: SavedTrustBinding; private set
    internal lateinit var configuredConnection: ConfiguredConnection; private set
    internal lateinit var microphone: AudioBinding; private set
    internal lateinit var speakers: AudioBinding; private set
    private val microphonePermission = ActivityPermissionSlot(this, android.Manifest.permission.RECORD_AUDIO,
        AudioOwner::attach, AudioOwner::detach, AudioOwner::permissionResult)
    internal lateinit var cameras: CameraBinding; private set
    private val cameraPermission = ActivityPermissionSlot(this, android.Manifest.permission.CAMERA,
        CameraOwner::attach, CameraOwner::detach, CameraOwner::permissionResult)
    internal lateinit var session: SessionCoordinator; private set
    private var displayObservation: Job? = null
    private val displayRoutes = ConnectionDisplayBinding(DisplayRouteTarget { session.selectDisplay(it) })
    private lateinit var powerBinding: StreamingPowerBinding
    internal lateinit var windowPolicy: ActivityWindowPolicy; private set
    private lateinit var nfc: NfcReadOwner
    private lateinit var tabletResolution: ActivityResolutionBinding

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val prefs = Prefs(this)
        connection = ConnectionOwner.get(applicationContext)
        savedComputers = ConnectionOwner.getSaved(applicationContext)
        configuredConnection = ConfiguredConnection(connection, AndroidConnectionPreferences.get(applicationContext), lifecycleScope,
            AndroidAttachmentOwner.get(applicationContext))
        configuredConnection.observeRemembered()
        cameras = CameraOwner.get(applicationContext)
        val cameraAccess = checkNotNull(CameraOwner.access)
        microphone = AudioOwner.get(applicationContext)
        speakers = AudioOwner.get(applicationContext, 2)
        val microphoneAccess = checkNotNull(AudioOwner.access(1))
        val speakerAccess = checkNotNull(AudioOwner.access(2))
        val (nfcOwner, nfcPreferences) = NfcOwner.get(applicationContext)
        nfc = nfcOwner
        powerBinding = StreamingPowerBinding(this)
        windowPolicy = ActivityWindowPolicy(this, prefs)
        windowPolicy.applyDisplaySettings()
        windowPolicy.applyOrientation()
        val tablet = TabletControl(capabilities = { width, height, fps -> RemoteMetadata.report(applicationContext, width, height, fps) })
        tabletResolution = ActivityResolutionBinding(getSystemService(android.hardware.display.DisplayManager::class.java),
            lifecycleScope, tablet.control, windowPolicy)
        session = SessionCoordinator(prefs, { runOnUiThread(it) },
            videoReceiver = RemoteDisplay(applicationContext), tablet = tablet)
        reportNativeResolution()
        setContent {
            BlentTheme {
                BlentMain(
                    penOnly = session.penOnlyMode,
                    updateAvailable = session.updateAvailable,
                    showThanks = session.showThanks,
                    onDismissThanks = session::dismissThanks,
                    presentation = session.presentation,
                    usbAuthenticated = connection.state.collectAsState().value.authenticated,
                    settings = session.settings,
                    onSurfaceReady = session::surfaceReady,
                    onSurfaceDestroyed = session::surfaceDestroyed,
                    displayRefreshRates = tabletResolution.refreshRates.collectAsState().value,
                    onSettingsEvent = ::settingsEvent,
                    connectionControls = { ConnectionControls(connection, configuredConnection, savedComputers) },
                    cameraControls = { CameraControls(cameras, cameraAccess); AudioControls(microphone, microphoneAccess); AudioControls(speakers, speakerAccess); NfcSettings(nfcOwner, nfcPreferences) },
                    inputControls = { session.InputControls() },
                )
                ConnectionPairingDialog(connection)
                NfcReadDialog(nfcOwner)
            }
        }
        // T1396: recreation retains the launch Intent; it is not a new attachment.
        if (savedInstanceState == null) accessoryIntent(intent)
        window.decorView.post { windowPolicy.enableImmersiveMode() }
    }

    private fun settingsEvent(event: SettingsEvent) {
        session.handle(event)
        when (event) {
            is SettingsEvent.Orientation -> windowPolicy.applyOrientation()
            is SettingsEvent.Brightness, is SettingsEvent.RefreshRate -> windowPolicy.applyDisplaySettings()
            else -> Unit
        }
    }

    private fun reportNativeResolution() {
        @Suppress("DEPRECATION")
        val metrics = android.util.DisplayMetrics().also {
            windowManager.defaultDisplay.getRealMetrics(it)
        }
        val x = metrics.widthPixels
        val y = metrics.heightPixels
        if (x <= 0 || y <= 0) return
        val xMm = millimetres(x, metrics.xdpi)
        val yMm = millimetres(y, metrics.ydpi)
        // Keep the physical dimensions on their corresponding pixel axes.
        if (x >= y) session.nativeResolution(x, y, xMm, yMm)
        else session.nativeResolution(y, x, yMm, xMm)
    }

    private fun millimetres(pixels: Int, dpi: Float): Int =
        if (dpi.isFinite() && dpi > 1f) (pixels / dpi * 25.4f).roundToInt() else 0

    override fun onConfigurationChanged(configuration: android.content.res.Configuration) {
        super.onConfigurationChanged(configuration)
        reportNativeResolution()
    }

    override fun onNewIntent(intent: Intent?) {
        super.onNewIntent(intent)
        if (!accessoryIntent(intent)) session.applyToken(restart = true)
    }

    private fun accessoryIntent(intent: Intent?): Boolean {
        if (intent?.action != UsbManager.ACTION_USB_ACCESSORY_ATTACHED) return false
        configuredConnection.attach()
        return true
    }

    override fun onGenericMotionEvent(event: android.view.MotionEvent): Boolean =
        session.hover(event, window.decorView.width, window.decorView.height) || super.onGenericMotionEvent(event)

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        tabletResolution.focus(hasFocus)
        if (hasFocus) {
            windowPolicy.enableImmersiveMode()
            windowPolicy.applyDisplaySettings()
        }
    }

    override fun onStart() {
        super.onStart()
        cameraPermission.attach()
        microphonePermission.attach()
        windowPolicy.start()
        tabletResolution.start()
        startWindowWake()
        powerBinding.start(session.powerDemandNow(), session.powerDemandUpdates())
        session.checkUpdate {
            try { packageManager.getPackageInfo(packageName, 0).versionName ?: "0" } catch (_: Exception) { "0" }
        }
        displayRoutes.apply(connection.state.value)
        reportNativeResolution()
        session.start()
        displayObservation?.cancel()
        displayObservation = lifecycleScope.launch { connection.state.collect { displayRoutes.apply(it) } }
    }

    // T1667: Android permits reader mode only for a resumed Activity.
    override fun onResume() {
        super.onResume()
        nfc.attach(AndroidNfcReader(this))
    }

    override fun onPause() {
        nfc.detach()
        super.onPause()
    }

    private fun startWindowWake() {
        val media = MediaScreenWakeSource(cameras.state, microphone.state, speakers.state)
        windowPolicy.startWake(combinedScreenWake(session.powerDemandNow(), media.current()),
            combine(session.powerDemandUpdates(), media.updates, ::combinedScreenWake))
    }

    override fun onStop() {
        displayObservation?.cancel(); displayObservation = null
        reportCleanup(cleanupAll(cameraPermission::detach, microphonePermission::detach,
            { super.onStop() }, { tabletResolution.stop() }, { windowPolicy.stop() }, { powerBinding.stop() }, { session.stop() }))
    }

    override fun onDestroy() {
        displayObservation?.cancel(); displayObservation = null
        reportCleanup(cleanupAll(cameraPermission::retire, microphonePermission::retire,
            { if (::powerBinding.isInitialized) powerBinding.stop() },
            { tabletResolution.stop() }, { super.onDestroy() }, { windowPolicy.stop() }))
    }

    private fun reportCleanup(failures: List<Exception>) {
        failures.forEach { android.util.Log.w("BlentLifecycle", "Cleanup incomplete", it) }
    }
}
