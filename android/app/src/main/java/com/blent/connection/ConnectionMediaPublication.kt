package com.blent.connection

/** Change-only media publication: retain transition before callbacks; close an
 * old lease before exposing a replacement. Metadata is never native proof. */
internal class ConnectionMediaPublication<O : LocalMediaOffer<*>, R : LocalMediaRoute<*>>(
    private val close: (ConnectionResourceLease) -> Unit, private val offer: (O) -> Unit, private val admit: (R) -> Unit,
) {
    private var offered: O? = null
    private var route: R? = null
    fun update(offer: O?, selected: R?) {
        require(offer == null || selected == null)
        if (offered == offer && route == selected) return
        val previous = route?.lease ?: offered?.lease
        val next = selected?.lease ?: offer?.lease
        offered = offer; route = selected // Retain transition before callbacks.
        if (previous != null && previous != next) close(previous)
        when {
            selected != null -> admit(selected)
            offer != null -> this.offer(offer)
        }
    }
}

/** Publish an invitation change without treating a route as native proof. */
internal class ConnectionRoutePublication<R : LocalPublishedRoute>(
    private val close: (ConnectionResourceLease) -> Unit,
    private val admit: (R) -> Unit,
    private val retainBeforeClose: Boolean,
) {
    private var route: R? = null

    fun update(selected: R?) {
        val previous = route
        if (previous == selected) return
        if (retainBeforeClose) route = selected
        previous?.let { close(it.lease) }
        if (!retainBeforeClose) route = selected
        selected?.let(admit)
    }
}
