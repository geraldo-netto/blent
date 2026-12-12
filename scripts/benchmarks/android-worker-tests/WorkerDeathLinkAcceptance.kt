package com.blent

import android.content.Context
import android.os.Build
import android.os.IBinder
import android.os.Process
import kotlinx.coroutines.*
import org.json.JSONObject
import java.io.File
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

/** Hold return from a real linkToDeath registration while the guest driver kills that worker. */
internal class WorkerDeathLinkAcceptance(private val context: Context, private val runId: String?) {
    private val timeline = NativeWorkerTimeline()
    private val release = CountDownLatch(1)
    private val death = CompletableDeferred<Unit>()
    private val original = CompletableDeferred<IBinder>()
    private val task = MediaTask.Camera(
        CameraEndpoint("a".repeat(64), 12345, 640, 480, 30, 3000), CameraLens.REAR, 0,
    )
    private val binding = NativeWorkerBinding(context, ::wrap, afterUnbind = { timeline.mark("unbound") })

    suspend fun exercise(): JSONObject = supervisorScope {
        val run = AndroidWorkerRun(binding, task, exitMillis = 500)
        val execution = launch(Dispatchers.Default) { runCatching { run.execute() } }
        try {
            observeBlockedRetirement(run)
        } finally {
            release.countDown()
            withContext(NonCancellable) {
                run.cancel()
                execution.join()
                run.retire()
                timeline.mark("retired")
            }
        }
        val successor = replacement()
        JSONObject().put("fingerprint", Build.FINGERPRINT).put("controller_pid", Process.myPid())
            .put("replacement_pid", successor).put("events", timeline.report())
    }

    private suspend fun observeBlockedRetirement(run: AndroidWorkerRun) {
        val binder = withTimeout(7000) { original.await() }
        withTimeout(7000) { death.await() }
        check(!binder.isBinderAlive)
        val fault = runCatching { run.retire() }.exceptionOrNull()
        check(fault is TimeoutCancellationException) { "Retired while the original death link was held" }
        timeline.mark("retirement_waiting")
    }

    private suspend fun replacement(): Int = supervisorScope {
        val pid = CompletableDeferred<Int>()
        timeline.mark("replacement_requested")
        val run = AndroidWorkerRun(context, task, report = { event ->
            if (event is WorkerEvent.Status && event.text.startsWith("pid=")) {
                timeline.mark("replacement_started")
                pid.complete(event.text.removePrefix("pid=").toInt())
            }
        })
        val execution = launch(Dispatchers.Default) { runCatching { run.execute() } }
        try {
            withTimeout(5000) { pid.await() }
        } finally {
            withContext(NonCancellable) {
                run.cancel()
                execution.join()
                run.retire()
            }
        }
    }

    private fun wrap(binder: IBinder): IBinder = object : IBinder by binder {
        private var relay: IBinder.DeathRecipient? = null

        override fun linkToDeath(recipient: IBinder.DeathRecipient, flags: Int) {
            val forwarding = IBinder.DeathRecipient {
                timeline.mark("binder_died")
                recipient.binderDied()
                death.complete(Unit)
            }
            relay = forwarding
            binder.linkToDeath(forwarding, flags)
            timeline.mark("native_link_registered")
            original.complete(binder)
            File(context.filesDir, "death-link-ready.json").writeText(JSONObject().put("run_id", runId)
                .put("process_name", context.packageName + ":camera").put("controller_pid", Process.myPid()).toString())
            check(release.await(10, TimeUnit.SECONDS)) { "Death-link fixture did not release its original registration" }
            timeline.mark("link_returned")
        }

        override fun unlinkToDeath(recipient: IBinder.DeathRecipient, flags: Int): Boolean {
            val removed = binder.unlinkToDeath(checkNotNull(relay), flags)
            timeline.mark("unlinked")
            return removed
        }
    }
}
