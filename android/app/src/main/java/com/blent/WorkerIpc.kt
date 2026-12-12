package com.blent

import android.os.IBinder
import android.os.Parcel
import android.view.Surface

internal object WorkerIpc {
    const val REQUEST = "com.blent.worker.1"
    const val EVENT = "com.blent.worker.event.1"
    const val START = 1
    const val STOP = 2
    const val EXIT = 3
    const val MAX_PARCEL = 600 * 1024
    private val envelope = WorkerParcelEnvelope(MAX_PARCEL)

    fun validate(data: Parcel, descriptor: String) = envelope.validate(data, descriptor)

    fun command(remote: IBinder, code: Int, generation: Long, task: String? = null, callback: IBinder? = null, surface: Surface? = null) {
        envelope.send(remote, code, REQUEST, generation, "Worker command rejected") { data ->
            if (code == START) {
                data.writeString(task)
                data.writeStrongBinder(callback)
                data.writeInt(if (surface == null) 0 else 1)
                surface?.writeToParcel(data, 0)
            }
        }
    }

    fun event(remote: IBinder, generation: Long, text: String) {
        envelope.send(remote, 1, EVENT, generation, "Worker event rejected") { it.writeString(text) }
    }
}
