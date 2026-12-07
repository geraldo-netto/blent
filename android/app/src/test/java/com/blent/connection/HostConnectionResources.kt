package com.blent.connection

import com.blent.connection.ConnectionManagement.Key
import com.blent.connection.ConnectionManagement.Outcome
import com.blent.connection.ConnectionManagement.Resource
import com.blent.connection.ConnectionResourceLease as Lease
import com.blent.connection.ConnectionResources.Install

/** Host peer for paired tablet protocol tests. The test drives one registration
 * per resource, including host write completion and local retirement barriers. */
internal class HostConnectionResources(private val connection: ConnectionTicket) {
    private enum class Stage { OFFERED, PREPARED, WRITING_COMMIT, COMMITTED, ADMITTED }

    private class Registration(val lease: Lease, val deadline: Long) {
        var stage = Stage.OFFERED
        var closing = false
        var permissionReported = false
        var rejected = false
        var peerRevoked = false
        var revokeWritten = false
        var settled = false
        var nativeRetired = false
        var channelsRetired = true
        val installed get() = stage == Stage.COMMITTED || stage == Stage.ADMITTED

        fun observe(now: Long): Boolean {
            require(now >= 0)
            if (now >= deadline) closing = true
            return !closing
        }
    }

    var request = 0L
    val generations = LongArray(Resource.entries.size) { 1 }
    private var connected = true
    private val registrations = mutableMapOf<Resource, Registration>()

    init { require(connection.epoch > 0) }

    fun begin(resource: Resource, owner: Long, now: Long, timeout: Long): Lease {
        check(connected && resource !in registrations && request < Long.MAX_VALUE)
        require(owner > 0 && now >= 0 && timeout in 1..600_000 && now <= Long.MAX_VALUE - timeout)
        val generation = generations[resource.ordinal]
        check(generation > 0)
        val lease = Lease(connection, Key(resource, request + 1, generation), owner)
        registrations[resource] = Registration(lease, now + timeout)
        request = lease.key.request
        return lease
    }

    private fun owned(lease: Lease): Registration {
        val entry = checkNotNull(registrations[lease.key.resource])
        check(entry.lease == lease)
        return entry
    }

    private fun online(lease: Lease): Registration {
        check(connected)
        return owned(lease).also { check(!it.settled) }
    }

    fun prepared(lease: Lease, now: Long): Boolean {
        val entry = online(lease)
        check(entry.stage == Stage.OFFERED && !entry.rejected)
        val active = entry.observe(now)
        entry.stage = Stage.PREPARED
        return active
    }

    fun permissionRequired(lease: Lease, now: Long): Boolean {
        val entry = online(lease)
        check(entry.stage == Stage.OFFERED && !entry.permissionReported && !entry.rejected)
        val active = entry.observe(now)
        entry.permissionReported = true
        return active
    }

    fun reject(lease: Lease, outcome: Outcome) {
        require(outcome in listOf(Outcome.UNAVAILABLE, Outcome.PERMISSION_DENIED, Outcome.BUSY, Outcome.FAILED))
        val entry = online(lease)
        check(entry.stage == Stage.OFFERED && !entry.rejected)
        entry.rejected = true
        entry.closing = true
    }

    fun startCommit(lease: Lease, now: Long) {
        val entry = online(lease)
        check(entry.stage == Stage.PREPARED && !entry.closing && now >= 0 && now < entry.deadline)
        entry.stage = Stage.WRITING_COMMIT
    }

    fun commit(lease: Lease, now: Long): Install {
        val entry = online(lease)
        check(entry.stage == Stage.WRITING_COMMIT)
        val active = entry.observe(now)
        entry.stage = Stage.COMMITTED
        entry.channelsRetired = false
        return if (active) Install.ACTIVATE else Install.DRAIN
    }

    fun admitted(lease: Lease, now: Long): Boolean {
        val entry = online(lease)
        check(entry.stage == Stage.COMMITTED)
        val active = entry.observe(now)
        entry.stage = Stage.ADMITTED
        return active
    }

    fun current(lease: Lease): Boolean {
        val entry = registrations[lease.key.resource] ?: return false
        return connected && entry.lease == lease && entry.stage == Stage.ADMITTED && !entry.closing
    }

    fun revoke(lease: Lease): Boolean {
        val entry = owned(lease)
        val changed = !entry.closing
        entry.closing = true
        return changed
    }

    fun peerRevoke(lease: Lease) {
        val entry = online(lease)
        check(!entry.peerRevoked)
        entry.peerRevoked = true
        entry.closing = true
    }

    fun revokeWritten(lease: Lease) {
        val entry = online(lease)
        check(entry.closing && entry.stage != Stage.WRITING_COMMIT && !entry.revokeWritten)
        entry.revokeWritten = true
    }

    fun readyToAck(lease: Lease): Boolean = online(lease).revokeWritten

    fun acknowledge(lease: Lease) {
        val entry = online(lease)
        check(entry.revokeWritten)
        entry.settled = true
    }

    fun expire(now: Long): Array<Lease?> {
        require(now >= 0)
        val expired = arrayOfNulls<Lease>(Resource.entries.size)
        for ((resource, entry) in registrations) {
            if (!entry.closing && entry.stage != Stage.ADMITTED && !entry.observe(now)) {
                expired[resource.ordinal] = entry.lease
            }
        }
        return expired
    }

    fun disconnect() {
        connected = false
        for (entry in registrations.values) {
            entry.closing = true
            entry.settled = true
        }
    }

    fun nativeRetired(lease: Lease) {
        val entry = owned(lease)
        check(entry.closing && !entry.nativeRetired)
        entry.nativeRetired = true
    }

    fun channelsRetired(lease: Lease) {
        val entry = owned(lease)
        check(entry.closing && entry.installed && !entry.channelsRetired)
        entry.channelsRetired = true
    }

    fun finish(lease: Lease) {
        val entry = owned(lease)
        check(entry.closing && entry.settled && entry.nativeRetired && entry.channelsRetired)
        val index = lease.key.resource.ordinal
        if (entry.installed) {
            generations[index] = if (lease.key.generation == Long.MAX_VALUE) 0 else lease.key.generation + 1
        }
        registrations.remove(lease.key.resource)
    }
}
