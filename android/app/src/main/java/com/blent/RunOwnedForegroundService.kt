package com.blent

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.IBinder

internal class RunForegroundSpec(
    val runExtra: String,
    val notification: RunForegroundNotification,
    val typedFromSdk: Int,
    val foregroundType: Int,
    val wakeTag: String,
    val promoteOnCreate: Boolean,
    val owns: (String?) -> Boolean,
    val stopped: (String?) -> Unit,
)

internal class RunForegroundNotification(
    val id: Int,
    val channel: String,
    val channelLabel: String,
    val title: String,
    val text: String,
    val icon: Int,
    val stop: RunForegroundStop? = null,
    val activityRequestCode: Int = id,
)

internal class RunForegroundStop(val action: String, val label: String, val resource: String)

/** Android service owns the wake lease it acquires. Run tokens are borrowed
 * from the application owner and cannot stop a later capture or playback. */
abstract class RunOwnedForegroundService internal constructor(private val spec: RunForegroundSpec) : Service() {
    private val wake = WakeLease { AndroidWakeHandles.foregroundCpu(this, spec.wakeTag) }
    private var run: String? = null
    private var ready = false

    final override fun onCreate() {
        super.onCreate()
        if (!spec.promoteOnCreate) return
        ready = promote()
        if (!ready) stopSelf()
    }

    final override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val requested = intent?.getStringExtra(spec.runExtra)
        if (isStop(intent)) {
            spec.stopped(requested)
            if (!spec.owns(run)) stopSelf()
        } else if (spec.owns(requested)) {
            startOwned(requested)
        } else if (!spec.owns(run)) {
            stopSelf()
        }
        return START_NOT_STICKY
    }

    private fun isStop(intent: Intent?): Boolean =
        spec.notification.stop?.let { intent?.action == it.action } == true

    private fun startOwned(requested: String?) {
        run = requested
        val promoted = if (spec.promoteOnCreate) ready else promote()
        if (!promoted) {
            spec.stopped(requested)
            stopSelf()
        }
    }

    private fun promote(): Boolean = try {
        val notice = notification()
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q && Build.VERSION.SDK_INT >= spec.typedFromSdk) {
            startForeground(spec.notification.id, notice, spec.foregroundType)
        } else startForeground(spec.notification.id, notice)
        wake.request(true)
        true
    } catch (_: Exception) { false }

    private fun notification(): Notification {
        val notice = spec.notification
        val manager = getSystemService(NotificationManager::class.java)
        manager.createNotificationChannel(NotificationChannel(notice.channel, notice.channelLabel, NotificationManager.IMPORTANCE_LOW))
        val activity = PendingIntent.getActivity(this, notice.activityRequestCode, Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE)
        return Notification.Builder(this, notice.channel)
            .setContentTitle(notice.title)
            .setContentText(notice.text)
            .setSmallIcon(notice.icon)
            .setContentIntent(activity)
            .setOngoing(true)
            .apply { notice.stop?.let { addAction(stopAction(it)) } }
            .build()
    }

    private fun stopAction(stop: RunForegroundStop): Notification.Action {
        val intent = Intent(this, javaClass).setAction(stop.action)
            .setData(Uri.parse("blent://${stop.resource}/$run")).putExtra(spec.runExtra, run)
        val pending = PendingIntent.getService(this, spec.notification.id, intent, PendingIntent.FLAG_IMMUTABLE)
        return Notification.Action.Builder(null, stop.label, pending).build()
    }

    final override fun onDestroy() {
        wake.retire()
        spec.stopped(run)
        super.onDestroy()
    }

    final override fun onBind(intent: Intent?): IBinder? = null
}
