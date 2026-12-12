package com.blent

import android.content.Context
import android.graphics.SurfaceTexture
import android.os.Build
import android.os.IBinder
import android.os.Parcel
import android.os.Process
import android.view.Surface
import kotlinx.coroutines.*
import org.json.JSONObject
import java.io.DataInputStream
import java.net.InetAddress
import java.net.ServerSocket
import java.net.Socket
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

internal class WorkerReplacementAcceptance(
    private val context: Context,
    private val medium: ReplacementMedium,
    private val scenario: ReplacementScenario,
) {
    private val timeline = NativeWorkerTimeline()

    suspend fun exercise(): JSONObject {
        val texture = SurfaceTexture(false)
        val surface = Surface(texture)
        return try {
            measure(surface)
        } finally {
            surface.release()
            texture.release()
        }
    }

    private suspend fun measure(surface: Surface): JSONObject = coroutineScope {
        val fence = OriginalReplacementFence(scenario, timeline)
        val lane = ResourceLane(this, {})
        listener().use { originalServer ->
            listener().use { replacementServer ->
                val bound = NativeWorkerBinding(context, fence::wrap) { timeline.mark("original_unbound") }
                val original = WorkerRequest(bound, originalServer, surface, scenario)
                val successor = WorkerRequest(context, replacementServer, surface, ReplacementScenario.SUCCESSOR)
                try {
                    exchange(lane, original, successor, fence)
                } finally {
                    fence.release()
                    lane.stop()
                }
            }
        }
    }

    private suspend fun exchange(lane: ResourceLane, original: WorkerRequest, successor: WorkerRequest,
        fence: OriginalReplacementFence): JSONObject {
        enqueue(lane, original)
        val originalPid = withContext(Dispatchers.IO) { original.listener.accept() }.use { peer ->
            val pid = connected(peer, original, "original")
            timeline.mark("replacement_requested")
            enqueue(lane, successor)
            releaseOriginal(peer, successor, fence)
            pid
        }
        val successorPid = withContext(Dispatchers.IO) { successor.listener.accept() }.use { peer ->
            connected(peer, successor, "replacement")
        }
        check(originalPid != successorPid)
        return JSONObject().put("fingerprint", Build.FINGERPRINT).put("controller_pid", Process.myPid())
            .put("medium", medium.name).put("scenario", scenario.name)
            .put("original_pid", originalPid).put("replacement_pid", successorPid).put("events", timeline.report())
    }

    private fun enqueue(lane: ResourceLane, request: WorkerRequest) {
        lane.replace(request::open, {}, retired = { proof ->
            if (request.selected != ReplacementScenario.SUCCESSOR && proof == ResourceRetirement.RETIRED) {
                timeline.mark("original_retired")
            }
        })
    }

    private inner class WorkerRequest(
        private val bound: Context, val listener: ServerSocket, private val surface: Surface,
        val selected: ReplacementScenario,
    ) {
        val admitted = CompletableDeferred<Unit>()
        val connected = CompletableDeferred<Unit>()

        fun open(): LifecycleRun {
            if (selected == ReplacementScenario.SUCCESSOR) timeline.mark("replacement_bound_requested")
            admitted.complete(Unit)
            val task = medium.task(selected, listener.localPort)
            return AndroidWorkerRun(bound, task, surface.takeIf { medium == ReplacementMedium.DISPLAY }, report = {
                if (medium.connected(it)) connected.complete(Unit)
            })
        }
    }

    private fun listener() = ServerSocket(0, 1, InetAddress.getLoopbackAddress()).also { it.soTimeout = 5000 }

    private suspend fun connected(peer: Socket, request: WorkerRequest, role: String): Int {
        val pid = withContext(Dispatchers.IO) {
            peer.soTimeout = 5000
            val remotePid = DataInputStream(peer.getInputStream()).readInt()
            check(remotePid > 1 && remotePid != Process.myPid())
            timeline.mark("${role}_socket_accepted")
            peer.getOutputStream().write(WorkerReplacementFixture.CONNECT_ACK)
            remotePid
        }
        withTimeout(5000) { request.connected.await() }
        timeline.mark("${role}_connected")
        return pid
    }

    private suspend fun releaseOriginal(peer: Socket, successor: WorkerRequest, fence: OriginalReplacementFence) {
        when (scenario) {
            ReplacementScenario.HELD_RETIREMENT -> releaseRetirement(peer, successor)
            ReplacementScenario.DELAYED_CONTROL -> releaseControl(fence, successor)
            ReplacementScenario.WORKER_LOSS -> loseOriginal(peer, successor, fence)
            ReplacementScenario.SUCCESSOR -> error("Expected an original retirement scenario")
        }
    }

    private suspend fun releaseRetirement(peer: Socket, successor: WorkerRequest) {
        withContext(Dispatchers.IO) {
            check(peer.getInputStream().read() == WorkerReplacementFixture.RETIRE_ENTERED)
            timeline.mark("original_retirement_held")
            delay(125)
            check(!successor.admitted.isCompleted)
            timeline.mark("original_retirement_released")
            peer.getOutputStream().write(WorkerReplacementFixture.RETIRE_RELEASE)
        }
    }

    private suspend fun releaseControl(fence: OriginalReplacementFence, successor: WorkerRequest) {
        withTimeout(2500) { fence.dead.await() }
        check(!successor.admitted.isCompleted)
        timeline.mark("original_control_still_held")
        fence.release()
    }

    private suspend fun loseOriginal(peer: Socket, successor: WorkerRequest, fence: OriginalReplacementFence) {
        check(!successor.admitted.isCompleted)
        timeline.mark("original_worker_loss_requested")
        withContext(Dispatchers.IO) { peer.getOutputStream().write(WorkerReplacementFixture.EXIT_WORKER) }
        withTimeout(2500) { fence.dead.await() }
    }
}

/** Observe Binder death and, in one case, hold return from the forwarded STOP. */
private class OriginalReplacementFence(
    private val scenario: ReplacementScenario, private val timeline: NativeWorkerTimeline,
) {
    private val gate = CountDownLatch(1)
    val dead = CompletableDeferred<Unit>()

    fun release() = gate.countDown()

    fun wrap(binder: IBinder): IBinder = object : IBinder by binder {
        private var relay: IBinder.DeathRecipient? = null

        override fun linkToDeath(recipient: IBinder.DeathRecipient, flags: Int) {
            val forwarding = IBinder.DeathRecipient {
                timeline.mark("original_binder_died")
                recipient.binderDied()
                dead.complete(Unit)
            }
            relay = forwarding
            binder.linkToDeath(forwarding, flags)
        }

        override fun unlinkToDeath(recipient: IBinder.DeathRecipient, flags: Int) =
            binder.unlinkToDeath(checkNotNull(relay), flags)

        override fun transact(code: Int, data: Parcel, reply: Parcel?, flags: Int): Boolean {
            val accepted = binder.transact(code, data, reply, flags)
            if (code == WorkerIpc.STOP && scenario == ReplacementScenario.DELAYED_CONTROL) {
                timeline.mark("original_control_held")
                check(gate.await(3, TimeUnit.SECONDS)) { "Original STOP return was not released" }
                timeline.mark("original_control_returned")
            }
            return accepted
        }
    }
}
