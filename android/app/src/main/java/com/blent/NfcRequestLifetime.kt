package com.blent

import java.io.IOException
import java.net.Socket

/** Owns one invitation's admitted reader, IO work and socket until each actually
 * returns. Close gates new use immediately. Settlement is sent exactly once,
 * outside the lock, after the last original obligation has retired. */
internal class NfcRequestLifetime(private val settled: () -> Unit) {
    private var accepting = true
    private var uses = 0
    private var socket: Socket? = null
    private var reported = false

    @Synchronized fun active() = accepting
    @Synchronized fun retired() = reported
    @Synchronized fun begin(): Boolean {
        if (!accepting) return false
        check(uses < 2) { "NFC request ownership exhausted" }
        uses++
        return true
    }

    fun complete() {
        val done = synchronized(this) {
            check(uses > 0)
            uses--
            settledLocked()
        }
        if (done) settled()
    }

    @Synchronized fun own(socket: Socket): Boolean {
        if (!accepting) return false
        check(this.socket == null)
        this.socket = socket
        return true
    }

    fun release(original: Socket) {
        val done = synchronized(this) {
            if (socket === original) closeSocket()
            settledLocked()
        }
        if (done) settled()
    }

    fun close() {
        val done = synchronized(this) {
            accepting = false
            closeSocket()
            settledLocked()
        }
        if (done) settled()
    }

    private fun closeSocket() {
        val original = socket ?: return
        try {
            original.close()
            socket = null
        } catch (_: IOException) { /* Exact descriptor remains held without closure proof. */ }
    }

    private fun settledLocked(): Boolean {
        if (accepting || uses != 0 || socket != null || reported) return false
        reported = true
        return true
    }
}
