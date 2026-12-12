package com.blent

import android.content.Context
import android.content.Intent
import android.os.Handler
import android.os.Looper
import com.blent.connection.ConnectionCameraAccess
import com.blent.connection.ConnectionOwner
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.android.asCoroutineDispatcher
import kotlinx.coroutines.cancel

/** Process camera owner holds only the application; Activity callbacks detach onStop. */
internal object CameraOwner {
    private var binding: CameraBinding? = null
    private var control: MediaActivityOwner<CameraCapturePermission>? = null
    private val prompts = LocalPermissionPrompts()
    private var observation: MediaAccessObservation<CameraAccessOffer, CameraEndpoint, CameraCaptureTarget>? = null
    private var scope: CoroutineScope? = null
    private var rotation: DisplayRotationSource? = null
    val access: MediaAccessControls<CameraAccessOffer>? get() = observation?.policy

    fun get(context: Context): CameraBinding {
        val app = context.applicationContext
        binding?.let { return it }
        val display = AndroidDisplayRotation(app)
        rotation = display
        val value = RemoteMediaBindings.camera(app, display::current, { control?.requestPermission() }, service = { run ->
            val intent = Intent(app, CameraService::class.java).putExtra(CAMERA_RUN_EXTRA, run)
            if (run != null) app.startForegroundService(intent) else app.stopService(intent)
        })
        binding = value
        display.start(value::rotationChanged)
        val dispatcher = CoroutineScope(SupervisorJob() + Handler(Looper.getMainLooper()).asCoroutineDispatcher())
        scope = dispatcher
        val access = ConnectionCameraAccess(ConnectionOwner.get(app))
        val accessObservation = MediaAccessObservation(access.offers, access.captures, value::hasPermission,
            value::useTarget, prompts, dispatcher, ::CameraCaptureTarget)
        observation = accessObservation
        control = cameraActivityOwner(value, accessObservation.policy, prompts)
        return value
    }

    fun attach(launch: (LocalPermissionPrompt) -> Boolean): LocalPermissionAttachment =
        checkNotNull(control) { "Camera owner not initialized" }.attach(launch)

    fun detach(identity: LocalPermissionAttachment): Boolean = control?.detach(identity) == true

    fun permissionResult(prompt: LocalPermissionPrompt, granted: Boolean): Boolean = prompts.result(prompt, granted)

    fun ownsService(run: String?): Boolean = binding?.ownsBackground(run) == true

    fun serviceStopped(run: String?) {
        binding?.backgroundStopped(run)
    }

    fun reset() {
        rotation?.stop()
        rotation = null
        observation?.retire()
        observation = null
        scope?.cancel()
        scope = null
        control?.clear()
        binding?.shutdown()
        CameraInvitations.endpoint.value = null
        binding = null
        control = null
        prompts.clear()
    }
}
