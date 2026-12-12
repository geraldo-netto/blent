package com.blent

import android.os.Binder
import android.os.IBinder
import android.os.Parcel
import android.os.Process

/** One bounded Parcel per one-way send. Only the protocol adapter owns payloads. */
internal class WorkerParcelEnvelope(private val maxBytes: Int) {
    fun validate(data: Parcel, descriptor: String, flags: Int? = null) {
        check(Binder.getCallingUid() == Process.myUid()) { "Foreign worker caller" }
        // Native Binder may add transport bits such as TF_ACCEPT_FDS.
        if (flags != null) require((flags and IBinder.FLAG_ONEWAY) != 0)
        require(data.dataSize() in 1..maxBytes) { "Worker parcel capacity exceeded" }
        data.enforceInterface(descriptor)
    }

    fun send(
        remote: IBinder, code: Int, descriptor: String, generation: Long, rejection: String,
        payload: (Parcel) -> Unit,
    ) {
        val data = Parcel.obtain()
        try {
            data.writeInterfaceToken(descriptor)
            data.writeLong(generation)
            payload(data)
            require(data.dataSize() <= maxBytes)
            check(remote.transact(code, data, null, IBinder.FLAG_ONEWAY)) { rejection }
        } finally { data.recycle() }
    }
}
