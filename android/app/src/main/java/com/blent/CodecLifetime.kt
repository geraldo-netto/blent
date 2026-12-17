package com.blent

import android.media.MediaCodec
import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.flow.first

/** Retirement closes admission immediately. Native destruction waits for every
 * operation that borrowed the codec; a stuck driver keeps its own storage alive. */
internal class CodecLifetime(
    override val codec: MediaCodec,
    private val park: Object.(Long) -> Unit = { wait(it) },
) : DecoderCodecAccess {
    companion object {
        // Activity recreation replaces DecoderSession, so an unfinished native
        // retirement must close admission across receiver instances as well.
        private val retiringOwners = ConcurrentHashMap.newKeySet<CodecLifetime>()
        private var starting = false
        private val startupDeadline = NativeDeadline("Decoder startup")
        private val retirementDeadline = NativeDeadline("Decoder cleanup")
        val startupStatus get() = startupDeadline.status
        val retirementStatus get() = retirementDeadline.status
        fun retirementPending(): Boolean = retiringOwners.isNotEmpty()

        // A stopped startup can hand a codec to retirement before finishing.
        // Only this locked snapshot can prove idle. Status changes just wake us.
        @Synchronized private fun pendingCleanup() = when {
            starting -> startupStatus
            retirementPending() -> retirementStatus
            else -> null
        }

        suspend fun awaitIdle() {
            while (true) {
                val status = pendingCleanup() ?: return
                status.first { it == null }
            }
        }

        @Synchronized fun beginStartup(): Boolean {
            if (starting || retirementPending()) return false
            starting = true
            startupDeadline.begin()
            return true
        }
        @Synchronized fun finishStartup() { starting = false; startupDeadline.finish() }
        @Synchronized private fun retiring(owner: CodecLifetime) {
            retiringOwners.add(owner)
            retirementDeadline.begin()
        }
        @Synchronized private fun released(owner: CodecLifetime) {
            retiringOwners.remove(owner)
            if (!retirementPending()) retirementDeadline.finish()
        }
    }
    private val gate = Object()
    private var users = 0
    // Scheduling hint only. Output may beat the returning queue call, so a
    // negative balance must cancel a later submission, never be clamped.
    private var pendingPictures = 0L
    // Allow ten more 10 ms dequeues after activity. A codec may drop a
    // picture without ever producing a matching output.
    private var quickPolls = 0
    @Volatile override var retired = false; private set
    @Volatile private var cleanup: Thread? = null
    @Volatile private var released = false
    // Completion means confirmed native release; thread bookkeeping may still unwind.
    val finished: Boolean get() = released

    override fun <T> use(block: () -> T): T? {
        synchronized(gate) {
            if (retired) return null
            users++
        }
        try { return block() }
        finally { synchronized(gate) { users--; gate.notifyAll() } }
    }

    fun pictureQueued() {
        synchronized(gate) {
            pendingPictures++
            quickPolls = 10
            gate.notifyAll()
        }
    }

    fun pictureReleased() {
        synchronized(gate) {
            pendingPictures--
            quickPolls = 10
        }
    }

    // Never hold a native borrow while parked. Recheck the codec periodically
    // even if the device emits output without a matching picture submission.
    fun waitIfIdle() {
        synchronized(gate) {
            if (retired) return
            if (pendingPictures != 0L && quickPolls > 0) quickPolls--
            else gate.park(200)
        }
    }

    fun closeAdmission() { synchronized(gate) { retired = true; gate.notifyAll() } }

    fun retire() {
        synchronized(gate) {
            retired = true
            gate.notifyAll()
            if (cleanup != null) return
            retiring(this)
            cleanup = Thread({
                if (destroy()) {
                    released = true
                    released(this)
                }
            }, "blent-codec-retire").apply { start() }
        }
    }

    fun awaitRetirement(milliseconds: Long) { cleanup?.join(milliseconds) }

    private fun awaitUsers() {
        synchronized(gate) {
            while (users != 0) {
                // An interrupt cannot authorize freeing borrowed native memory.
                try { gate.wait() } catch (_: InterruptedException) {}
            }
        }
    }

    private fun destroy(): Boolean {
        awaitUsers()
        try { codec.stop() } catch (error: Exception) {
            android.util.Log.w("BlentVideo", "Decoder stop failed; attempting release", error)
        }
        return try { codec.release(); true } catch (error: Exception) {
            android.util.Log.e("BlentVideo", "Decoder release failed; replacement remains disabled", error)
            false
        }
    }
}
