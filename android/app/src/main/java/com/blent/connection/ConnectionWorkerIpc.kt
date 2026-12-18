package com.blent.connection

import android.os.IBinder
import android.os.Parcel
import com.blent.WorkerParcelEnvelope

/** Same-UID Android adapter for bounded private connection metadata only. */
internal object ConnectionWorkerIpc {
    const val REQUEST = "com.blent.connection.worker.1"
    const val EVENT = "com.blent.connection.worker.event.1"
    const val START = 1
    const val CONTROL = 2
    const val STOP = 3
    const val EXIT = 4
    const val START_TRUST = 5
    const val MAX_PARCEL = 8192
    private val envelope = WorkerParcelEnvelope(MAX_PARCEL)

    fun validate(data: Parcel, descriptor: String, flags: Int) = envelope.validate(data, descriptor, flags)
    fun generation(data: Parcel): Long = data.readLong().also { require(it > 0) }
    fun bytes(data: Parcel): ByteArray = requireNotNull(data.createByteArray()).also {
        require(it.size in 2..ConnectionWorkerCodec.LIMIT)
    }
    fun end(data: Parcel) { require(data.dataAvail() == 0) { "Trailing connection IPC data" } }

    fun command(remote: IBinder, code: Int, generation: Long, bytes: ByteArray? = null, callback: IBinder? = null) {
        require(code in START..START_TRUST && generation > 0)
        envelope.send(remote, code, REQUEST, generation, "Connection IPC rejected") { data ->
            if (code == START || code == CONTROL || code == START_TRUST) {
                requireNotNull(bytes)
                require(bytes.size in 2..ConnectionWorkerCodec.LIMIT)
                data.writeByteArray(bytes)
            }
            if (code == START || code == START_TRUST) data.writeStrongBinder(requireNotNull(callback))
        }
    }

    /** Owns the bounded encoding from admission through the original delivery. */
    class EncodedEvent(event: ConnectionWorkerEvent) {
        private val bytes = ConnectionWorkerCodec.event(event)

        fun send(remote: IBinder, generation: Long) {
            require(generation > 0)
            envelope.send(remote, 1, EVENT, generation, "Connection IPC rejected") {
                it.writeByteArray(bytes)
            }
        }
    }
}
