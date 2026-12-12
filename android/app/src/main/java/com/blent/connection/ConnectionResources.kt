package com.blent.connection

import com.blent.connection.ConnectionResourceLease as Lease
import com.blent.connection.ConnectionManagement.Key
import com.blent.connection.ConnectionManagement.Outcome

/** Tablet resource slots owned by one authenticated connection event loop.
 * Reserve bounded management output before outgoing transitions. Queue events in
 * wire order through cancellation. Failed writes disconnect the connection. */
internal class ConnectionResources(private val connection: ConnectionTicket) : ConnectionDeadlineSource {
    enum class Install { ACTIVATE, DRAIN }
    /** Session effects may observe the lease policy and own only publication/consumer evidence. */
    interface Binding {
        val lease: Lease
        val closing: Boolean
        val installed: Boolean
        val nativeRetired: Boolean
        val channelsRetired: Boolean
        val settled: Boolean
        var consumersRetired: Boolean
        var ackQueued: Boolean
        var deferred: ConnectionManagement.Offer?
    }
    private enum class Stage { OFFERED, PREPARED, COMMITTED, ADMITTED }
    private class Slot(override val lease: Lease, val deadline: Long) : Binding {
        override var consumersRetired = false
        override var ackQueued = false
        override var deferred: ConnectionManagement.Offer? = null
        var stage = Stage.OFFERED
        override var closing = false
        var permissionReported = false
        var rejected = false
        var peerRevoke = false
        override var settled = false
        override var installed = false
        override var nativeRetired = false
        override var channelsRetired = true
        fun live(now: Long) { check(!closing && now >= 0 && now < deadline) }
    }
    var connected = true
        private set
    private val lastRequests = LongArray(ConnectionManagement.Resource.entries.size)
    private val generations = LongArray(ConnectionManagement.Resource.entries.size) { 1 }
    private val slots = arrayOfNulls<Slot>(ConnectionManagement.Resource.entries.size)
    init { require(connection.epoch > 0) }

    fun offer(key: Key, owner: Long, now: Long, timeout: Long): Lease {
        require(key.request > 0 && key.generation > 0)
        check(connected && owner > 0)
        require(now >= 0 && timeout in 1..600_000 && now <= Long.MAX_VALUE - timeout)
        val index = key.resource.ordinal
        check(slots[index] == null)
        check(key.request > lastRequests[index] && key.generation == generations[index])
        val lease = Lease(connection, key, owner)
        slots[index] = Slot(lease, now + timeout)
        lastRequests[index] = key.request
        return lease
    }
    private fun slot(lease: Lease): Slot {
        val slot = checkNotNull(slots[lease.key.resource.ordinal])
        require(slot.lease == lease) { "Stale resource lease" }
        return slot
    }
    fun binding(resource: ConnectionManagement.Resource): Binding? = slots[resource.ordinal]
    fun binding(lease: Lease): Binding = slot(lease)
    private fun online(lease: Lease): Slot {
        check(connected)
        val slot = slot(lease)
        check(!slot.settled)
        return slot
    }
    fun owns(lease: Lease, now: Long): Boolean {
        require(now >= 0)
        val slot = slots[lease.key.resource.ordinal] ?: return false
        return connected && slot.lease == lease && !slot.closing &&
            (slot.stage == Stage.ADMITTED || now < slot.deadline)
    }
    fun current(lease: Lease): Boolean {
        val slot = slots[lease.key.resource.ordinal] ?: return false
        return connected && slot.lease == lease && !slot.closing && slot.stage == Stage.ADMITTED
    }
    fun revoke(lease: Lease): Boolean {
        val slot = slot(lease)
        val changed = !slot.closing
        slot.closing = true
        return changed
    }
    fun expire(now: Long): Array<Lease?> {
        require(now >= 0)
        val expired = arrayOfNulls<Lease>(slots.size)
        for ((index, slot) in slots.withIndex()) {
            if (slot != null && !slot.closing && slot.stage != Stage.ADMITTED && now >= slot.deadline) {
                slot.closing = true
                expired[index] = slot.lease
            }
        }
        return expired
    }
    /** Link loss waives peer settlement only, never native/borrow retirement. */
    fun disconnect(onSlot: (Binding, Boolean) -> Unit = { _, _ -> }) {
        connected = false
        for (slot in slots.filterNotNull()) {
            val wasOpen = !slot.closing
            slot.closing = true
            slot.settled = true
            slot.deferred = null
            onSlot(slot, wasOpen)
        }
    }
    fun nativeRetired(lease: Lease) {
        val slot = slot(lease)
        check(slot.closing && !slot.nativeRetired)
        slot.nativeRetired = true
    }
    /** Both display/control channels must retire for DISPLAY. After link loss,
     * actual consumer/writer exit replaces unavailable peer terminal evidence. */
    fun channelsRetired(lease: Lease) {
        val slot = slot(lease)
        check(slot.closing && slot.installed && !slot.channelsRetired)
        slot.channelsRetired = true
    }
    fun finish(lease: Lease) {
        val slot = slot(lease)
        check(slot.closing && slot.settled && slot.nativeRetired && slot.channelsRetired)
        val index = lease.key.resource.ordinal
        if (slot.installed) {
            // Zero is an exhausted sentinel rejected by offer; never overflow.
            generations[index] = if (generations[index] == Long.MAX_VALUE) 0 else generations[index] + 1
        }
        slots[index] = null
    }
    /** Local preparation and consent precede Prepared. Commit still gates media. */
    fun prepared(lease: Lease, now: Long) {
        val slot = online(lease)
        check(slot.stage == Stage.OFFERED && !slot.rejected)
        slot.live(now)
        slot.stage = Stage.PREPARED
    }
    fun permissionRequired(lease: Lease, now: Long) {
        val slot = online(lease)
        check(slot.stage == Stage.OFFERED && !slot.permissionReported && !slot.rejected)
        slot.live(now)
        slot.permissionReported = true
    }
    /** REVOKED is reserved for final ACK. Failure after Prepared uses Revoke. */
    fun reject(lease: Lease, outcome: Outcome) {
        require(outcome in listOf(Outcome.UNAVAILABLE, Outcome.PERMISSION_DENIED, Outcome.BUSY, Outcome.FAILED))
        val slot = online(lease)
        check(slot.stage == Stage.OFFERED && !slot.rejected)
        check(!slot.closing)
        slot.rejected = true
        slot.closing = true
    }
    /** Process the complete Commit before the next envelope. DRAIN installs
     * and closes a crossing generation without granting media authority. */
    fun commit(lease: Lease, now: Long): Install {
        val slot = online(lease)
        require(now >= 0)
        check(slot.stage == Stage.PREPARED && !slot.peerRevoke)
        slot.closing = slot.closing || now >= slot.deadline
        slot.stage = Stage.COMMITTED
        slot.installed = true
        slot.channelsRetired = false
        return if (slot.closing) Install.DRAIN else Install.ACTIVATE
    }
    /** Admission grants a current lease, not proof of successful media playback. */
    fun admitted(lease: Lease, now: Long) {
        val slot = online(lease)
        check(slot.stage == Stage.COMMITTED)
        slot.live(now)
        slot.stage = Stage.ADMITTED
    }
    fun peerRevoke(lease: Lease): Boolean {
        val slot = online(lease)
        check(!slot.peerRevoke)
        slot.peerRevoke = true
        return revoke(lease)
    }
    /** Queue the acknowledgement only when ready. Settle after its full write. */
    fun acknowledge(lease: Lease) {
        check(readyToAck(lease))
        online(lease).settled = true
    }
    fun readyToAck(lease: Lease): Boolean {
        val slot = online(lease)
        return slot.closing && slot.peerRevoke && slot.nativeRetired && slot.channelsRetired
    }
    override fun nextDeadline(): ConnectionDeadline {
        var earliest: Long? = null
        for (slot in slots) {
            if (slot == null || slot.closing || slot.stage == Stage.ADMITTED) continue
            val current = earliest
            if (current == null || slot.deadline < current) earliest = slot.deadline
        }
        return ConnectionDeadline.at(earliest)
    }
}
