package com.blent.connection

/** Main-process invitation metadata. The connection worker owns this exact
 * loopback listener. NFC consent and reader-mode hardware stay in the Activity. */
internal data class LocalNfcRoute(
    override val lease: ConnectionResourceLease,
    override val credential: ConnectionManagement.Credential,
    override val port: Int,
    override val profile: ConnectionManagement.Nfc,
) : LocalMediaRoute<ConnectionManagement.Nfc> {
    init {
        ConnectionLocalLease.validate(lease, ConnectionManagement.Resource.NFC)
        require(port in 1..65535)
        ConnectionManagement.encode(ConnectionManagement.Offer(lease.key, credential, profile))
    }
}

internal interface LocalNfcProjection { fun nfc(): LocalNfcRoute? }
internal interface LocalNfcControl : LocalNfcProjection {
    fun nfcConsumerRetired(lease: ConnectionResourceLease, now: Long): Boolean
}
