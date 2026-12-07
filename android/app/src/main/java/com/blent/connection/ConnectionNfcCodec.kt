package com.blent.connection

import java.io.DataInputStream
import java.io.DataOutputStream

/** Private worker metadata only. NFC tag bytes travel over the mux channel. */
internal object ConnectionNfcCodec {
    private val resource = ConnectionManagement.Resource.NFC
    fun lease(out: DataOutputStream, value: ConnectionResourceLease) = ConnectionAuthorityCodec.lease(out, value, resource)
    fun lease(input: DataInputStream): ConnectionResourceLease = ConnectionAuthorityCodec.lease(input, resource)

    fun route(out: DataOutputStream, value: LocalNfcRoute) {
        lease(out, value.lease)
        out.writeInt(value.port)
        out.write(value.credential.bytes())
        out.writeShort(value.profile.waitSeconds)
    }

    fun route(input: DataInputStream): LocalNfcRoute {
        val lease = lease(input)
        val port = input.readInt()
        val credential = ConnectionManagement.Credential(ByteArray(32).also(input::readFully))
        return LocalNfcRoute(lease, credential, port, ConnectionManagement.Nfc(input.readUnsignedShort()))
    }
}
