package com.blent.connection

import java.io.DataInputStream
import java.io.DataOutputStream

/** Strict booleans shared by flat private metadata codecs. */
internal object ConnectionControlFields {
    fun bool(input: DataInputStream): Boolean = when (input.readUnsignedByte()) {
        0 -> false
        1 -> true
        else -> error("Invalid control boolean")
    }
}

/** Media metadata tags are disjoint and preserve the existing display schema. */
internal object ConnectionMediaCodec {
    fun write(out: DataOutputStream, value: ConnectionWorkerEvent.Media) {
        when (value) {
            is ConnectionWorkerEvent.Display -> { out.writeByte(6); ConnectionDisplayCodec.write(out, value.route) }
            is ConnectionWorkerEvent.DisplayClosed -> { out.writeByte(7); ConnectionAuthorityCodec.lease(out, value.lease) }
            is ConnectionWorkerEvent.ConsentMedia -> ConsentMediaCodec.event(out, value)
            is ConnectionWorkerEvent.NfcRoute -> { out.writeByte(15); ConnectionNfcCodec.route(out, value.route) }
            is ConnectionWorkerEvent.NfcClosed -> { out.writeByte(16); ConnectionNfcCodec.lease(out, value.lease) }
        }
    }
    fun read(input: DataInputStream, code: Int): ConnectionWorkerEvent.Media = when (code) {
        6 -> ConnectionWorkerEvent.Display(ConnectionDisplayCodec.read(input))
        7 -> ConnectionWorkerEvent.DisplayClosed(ConnectionAuthorityCodec.lease(input))
        15 -> ConnectionWorkerEvent.NfcRoute(ConnectionNfcCodec.route(input))
        16 -> ConnectionWorkerEvent.NfcClosed(ConnectionNfcCodec.lease(input))
        else -> ConsentMediaCodec.event(input, code)
    }
}
