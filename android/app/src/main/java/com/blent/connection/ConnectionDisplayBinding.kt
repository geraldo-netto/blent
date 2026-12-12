package com.blent.connection

import com.blent.DisplayEndpoint
import com.blent.DisplayRouteTarget

/** Activity-owned boundary adapter. Main-thread calls only; no Context, native
 * work or application-owned Activity reference. Untouched state preserves ADB.
 * Each source transition is applied once, even when both endpoints are null.
 * Metadata and repeated observations retain the same original transition identity. */
internal class ConnectionDisplayBinding(private val target: DisplayRouteTarget) {
    private var selected: Any? = null
    fun apply(view: ConnectionView) {
        val selection = view.displaySelection ?: return
        if (selected === selection) return
        selected = selection
        val route = admitted(view)?.route
        target.selectDisplay(route?.let { DisplayEndpoint(it.credential.bytes().toHexString(), it.displayPort, it.controlPort) })
    }
    private fun admitted(view: ConnectionView): ConnectionDisplayChoice? {
        if (!view.active || !view.authenticated) return null
        val choice = view.display ?: return null
        return choice.takeIf { view.peer?.ticket == it.route.lease.connection }
    }
}
