package com.blent

import android.os.Process
import android.view.Surface
import kotlinx.coroutines.awaitCancellation
import java.io.DataInputStream
import java.io.DataOutputStream
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.Socket

internal enum class ReplacementScenario(val credential: Char) {
    HELD_RETIREMENT('b'), DELAYED_CONTROL('c'), WORKER_LOSS('d'), SUCCESSOR('e');

    val token get() = credential.toString().repeat(64)

    companion object {
        fun from(token: String?) = entries.firstOrNull { it.token == token }
    }
}

internal enum class ReplacementMedium {
    DISPLAY, CAMERA, AUDIO;

    fun task(scenario: ReplacementScenario, port: Int): MediaTask = when (this) {
        DISPLAY -> MediaTask.Display(DisplayRoutes(1, scenario.token, port, if (port == 1) 2 else 1),
            DecoderFormat("video/avc", 640, 480, 30))
        CAMERA -> MediaTask.Camera(CameraEndpoint(scenario.token, port, 640, 480, 30, 3000), CameraLens.REAR, 0)
        AUDIO -> MediaTask.Audio(AudioEndpoint(scenario.token, port, 1, 1, 40, false), AudioPreferences(0, false))
    }

    fun connected(event: WorkerEvent): Boolean = when (this) {
        DISPLAY -> event is WorkerEvent.Display && event.connected
        else -> event is WorkerEvent.Status && event.text == "fixture-socket-connected"
    }

    fun receipt(): WorkerEvent = when (this) {
        DISPLAY -> WorkerEvent.Display(true, 0f, 0f, null, null, DecoderDiagnostics(null, false))
        else -> WorkerEvent.Status("fixture-socket-connected")
    }
}

internal object WorkerReplacementFixture {
    const val CONNECT_ACK = 20
    const val RETIRE_ENTERED = 21
    const val RETIRE_RELEASE = 22
    const val EXIT_WORKER = 23

    fun create(task: MediaTask, surface: Surface?, report: (WorkerEvent) -> Unit): LifecycleRun? = when (task) {
        is MediaTask.Display -> create(task.routes.token, task.routes.videoPort, ReplacementMedium.DISPLAY, report)
            ?.also { check(surface?.isValid == true) }
        is MediaTask.Camera -> create(task.endpoint.token, task.endpoint.port, ReplacementMedium.CAMERA, report)
        is MediaTask.Audio -> create(task.endpoint.token, task.endpoint.port, ReplacementMedium.AUDIO, report)
        else -> null
    }

    private fun create(token: String?, port: Int, medium: ReplacementMedium, report: (WorkerEvent) -> Unit): LifecycleRun? =
        ReplacementScenario.from(token)?.let { ReplacementSocket(it, port, medium, report) }
}

/** Real loopback connection with bounded I/O, used in place of hardware media setup. */
private class ReplacementSocket(
    private val scenario: ReplacementScenario, private val port: Int, private val medium: ReplacementMedium,
    private val report: (WorkerEvent) -> Unit,
) : LifecycleRun {
    private val socket = Socket()

    override suspend fun execute() {
        socket.soTimeout = 4000
        socket.connect(InetSocketAddress(InetAddress.getLoopbackAddress(), port), 4000)
        val output = DataOutputStream(socket.getOutputStream())
        val input = DataInputStream(socket.getInputStream())
        output.writeInt(Process.myPid())
        check(input.readUnsignedByte() == WorkerReplacementFixture.CONNECT_ACK)
        report(medium.receipt())
        if (scenario == ReplacementScenario.WORKER_LOSS) {
            check(input.readUnsignedByte() == WorkerReplacementFixture.EXIT_WORKER)
            Process.killProcess(Process.myPid())
        }
        awaitCancellation()
    }

    override fun cancel() {}

    override suspend fun retire() {
        socket.use {
            if (scenario == ReplacementScenario.HELD_RETIREMENT && socket.isConnected) {
                socket.getOutputStream().write(WorkerReplacementFixture.RETIRE_ENTERED)
                check(socket.getInputStream().read() == WorkerReplacementFixture.RETIRE_RELEASE)
            }
        }
    }
}
