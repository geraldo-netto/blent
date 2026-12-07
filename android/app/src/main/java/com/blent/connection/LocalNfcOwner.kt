package com.blent.connection

/** The worker may open a byte channel after authenticated Commit. Only the
 * foreground NFC owner may authorize the reader. Both must settle before reuse. */
internal class LocalNfcOwner(
    override val offer: ConnectionSessionEvent.Offered,
    endpoints: ConnectionEndpoints,
    block: Int,
    limits: ConnectionRunLimits,
    authority: ConnectionResourceAuthority,
) : LocalResourceOwnership, LocalNfcControl, ConnectionDeadlineSource {
    private val native = LocalMediaResource(offer, endpoints, block, limits, authority, NfcLocalPermit) {}
    private var now = 0L

    override fun open(now: Long, factory: (Long) -> LocalEndpoint) {
        native.open(now, factory)
        native.prepare(now)
    }
    override fun advance(now: Long) { this.now = now; native.advance(now) }
    override fun admit(now: Long) { this.now = now; native.admit(now) }
    override fun stop(now: Long) { this.now = now; native.stop(now) }
    override fun nfc(): LocalNfcRoute? = native.project(now, LocalResourceGroup::nfcRoute)
    override fun nfcConsumerRetired(lease: ConnectionResourceLease, now: Long): Boolean =
        native.consumerRetired(lease, now)
    override fun retired(): Boolean = native.retired()
    override fun quarantined(): Boolean = native.quarantined()
    override fun nextDeadline(): ConnectionDeadline = native.nextDeadline()
}

private object NfcLocalPermit : LocalResourcePermit {
    override fun opening(lease: ConnectionResourceLease) = lease.key.resource == ConnectionManagement.Resource.NFC
    override fun admission(lease: ConnectionResourceLease) = opening(lease)
}
