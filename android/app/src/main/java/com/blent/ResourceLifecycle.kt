package com.blent

/** A run retains ownership until execute and retire finish. Cancellation only
 * requests Stop; it never proves native retirement or authorizes replacement. */
internal interface LifecycleRun {
    suspend fun execute()
    fun cancel()
    suspend fun retire()
}

internal data class AudioLifecycleState(
    val preferences: AudioPreferences,
    val status: String,
    val sharing: Boolean = false,
    val pending: AudioEndpoint? = null,
    val adbRevision: Long? = null,
    val usbWorker: MediaWorkerStatus? = null,
)

internal data class CameraLifecycleState(
    val endpoint: CameraEndpoint? = null,
    val selected: CameraLens? = null,
    val adbRevision: Long? = null,
    val status: String = "Start camera sharing on your computer.",
    val usbWorker: MediaWorkerStatus? = null,
)

/** Latest worker status for one original USB consent owner. */
internal class MediaWorkerStatus(private val owner: Any, private val text: String, private val ongoing: Boolean) {
    fun forOffer(offer: MediaAccessOffer): String? = text.takeIf { offer.owner === owner }

    fun stopRequested(): MediaWorkerStatus =
        if (ongoing) MediaWorkerStatus(owner, "Worker stop requested.", ongoing = false) else this
}
