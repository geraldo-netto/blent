package com.blent.connection

/** Local opening and protocol admission are independent consent boundaries.
 * Implementations are prompt and include original runtime lifetime ownership. */
internal interface LocalResourcePermit {
    fun opening(lease: ConnectionResourceLease): Boolean
    fun admission(lease: ConnectionResourceLease): Boolean
}

/** Display requires no Android camera/audio permission. Other roles deny by
 * default and require their explicit, independently owned consent adapter. */
internal object DisplayLocalPermit : LocalResourcePermit {
    override fun opening(lease: ConnectionResourceLease) = lease.key.resource == ConnectionManagement.Resource.DISPLAY
    override fun admission(lease: ConnectionResourceLease) = opening(lease)
}
