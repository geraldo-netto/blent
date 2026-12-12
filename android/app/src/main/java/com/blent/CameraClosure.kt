package com.blent

/** One original device. The worker waits; the camera callback handler only signals. */
internal class CameraClosure<T : Any>(private val requestClose: (T) -> Unit) {
    private val lock = java.lang.Object()
    private var original: T? = null
    private var requested = false
    private var retired = false

    fun bind(value: T) = synchronized(lock) {
        check(original == null || original === value) { "Camera closure identity changed" }
        original = value
    }

    fun completed(value: T) = synchronized(lock) {
        if (original !== value) return@synchronized
        retired = true
        lock.notifyAll()
    }

    fun close(value: T) {
        val request = synchronized(lock) {
            check(original === value) { "Camera closure identity mismatch" }
            (!requested).also { requested = true }
        }
        try {
            if (request) requestClose(value)
        } finally {
            awaitClosure()
        }
    }

    // Neither a failed request nor interruption fences the device's surface access.
    // Keep the worker and its dependent cleanup stack until this original closes.
    private fun awaitClosure() {
        var interrupted = false
        synchronized(lock) {
            while (!retired) {
                try { lock.wait() }
                catch (_: InterruptedException) { interrupted = true }
            }
        }
        if (interrupted) Thread.currentThread().interrupt()
    }
}
