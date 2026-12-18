package com.blent

import okhttp3.WebSocket
import org.json.JSONObject

/** Wires the control transport to the Android input surface. Both serialize
 * input and socket handshakes on the input surface's monitor. */
internal class TabletControl(
    factory: WebSocket.Factory = defaultControlClient(),
    initialConnectionGeneration: Long = 0,
    initialSettingsGeneration: Long = 0,
    capabilities: suspend (Int, Int, Int) -> JSONObject = DecoderCapabilities::report,
) {
    val input: TouchCapture = TouchCapture(::connected, ::send, ::sendTouch)
    val control: ControlSession = ControlSession(input, input.motion, factory, initialConnectionGeneration, initialSettingsGeneration, capabilities)

    private fun connected(): Boolean = control.isControlConnected()

    private fun send(message: JSONObject, sampleTimeMs: Long?): Unit = control.sendWhenConnected(message, sampleTimeMs)

    private fun sendTouch(message: TouchMessage, sampleTimeMs: Long?): Unit =
        control.sendTouchWhenConnected(message, sampleTimeMs)
}
