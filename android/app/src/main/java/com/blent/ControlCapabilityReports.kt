package com.blent

import android.os.Build
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import okhttp3.WebSocket
import org.json.JSONObject

/** One decoder report for the latest offered scope and format. The original
 * socket is passed back to the control owner under the shared input monitor. */
internal class ControlCapabilityReports(
    private val lock: Any,
    private val scope: CoroutineScope,
    private val query: suspend (Int, Int, Int) -> JSONObject,
    private val publish: (WebSocket, JSONObject) -> Unit,
) {
    private data class Request(val format: Triple<Int, Int, Int>, val scope: String)
    private var job: Job? = null
    private var pending: Request? = null
    private var offeredScope: String? = null

    fun reset() {
        cancelRequest()
        offeredScope = null
    }

    private fun cancelRequest() {
        job?.cancel()
        job = null
        pending = null
    }

    fun applyOffer(message: JSONObject) {
        if (!message.has("decoder_protocol") && !message.has("video_width") && message.optString("status") != "connected") return
        val version = message.opt("decoder_protocol")
        val candidate = message.opt("decoder_scope") as? String
        offeredScope = candidate?.takeIf {
            version == 2 && it.length in 1..96 && it.all { char -> char.code in 33..126 }
        }
    }

    fun request(source: WebSocket, format: DecoderFormat?) {
        val offered = offeredScope
        if (format == null || offered == null) {
            cancelRequest()
            return
        }
        val request = Request(Triple(format.width, format.height, format.fps), offered)
        if (pending == request) return
        pending = request
        job?.cancel()
        job = scope.launch {
            val (width, height, fps) = request.format
            val available = awaitCapabilities(query = { query(width, height, fps) })
            val value = scoped(available, request.scope)
            synchronized(lock) {
                if (isActive && pending == request) {
                    publish(source, JSONObject().put("type", "decoders").put("capabilities", value))
                }
            }
        }
    }

    private fun scoped(report: JSONObject, scope: String): JSONObject =
        report.put("protocol", 2).put("scope", scope)
            .put("software", ProfileSoftware.fingerprint(Build.FINGERPRINT, ProfileBuild.SOURCE_ID))
}
