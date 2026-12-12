package com.blent

import android.content.pm.ServiceInfo

internal const val CAMERA_RUN_EXTRA = "camera_run"

/** Keeps an explicitly started camera alive while the Activity is hidden/locked. */
class CameraService : RunOwnedForegroundService(RunForegroundSpec(
    runExtra = CAMERA_RUN_EXTRA,
    notification = RunForegroundNotification(2, "blent_camera", "Blent camera", "Blent camera sharing",
        "Camera controlled by Blent on your computer", android.R.drawable.ic_menu_camera, activityRequestCode = 0),
    typedFromSdk = 30,
    foregroundType = ServiceInfo.FOREGROUND_SERVICE_TYPE_CAMERA,
    wakeTag = "Blent::Camera",
    promoteOnCreate = true,
    owns = CameraOwner::ownsService,
    stopped = CameraOwner::serviceStopped,
))
