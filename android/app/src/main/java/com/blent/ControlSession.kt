package com.blent

import android.util.Log
import com.blent.activity.DisplayActivitySource
import com.blent.activity.DisplayActivityView
import com.blent.activity.DisplayActivityUpdate
import android.os.SystemClock
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import okhttp3.*
import okio.utf8Size
import org.json.JSONObject
import java.util.concurrent.TimeUnit

internal const val CONTROL_LOG_TAG = "BlentTouch"

internal fun defaultControlClient(): OkHttpClient = OkHttpClient.Builder()
    .readTimeout(0, TimeUnit.SECONDS)
    .connectTimeout(5, TimeUnit.SECONDS)
    .pingInterval(5, TimeUnit.SECONDS)
    .build()

/** Motion state changed by a connection reset or host greeting, under the shared input lock. */
internal interface ControlInputState {
    fun reset()
    fun forgetTouches()
    fun setTouchEnabled(enabled: Boolean)
    fun setPenEnabled(enabled: Boolean)
    fun setDirectInput(status: JSONObject?) {}
}

/** Owns authentication, host metadata and socket lifetime; never interprets MotionEvents. */
internal class ControlSession(
    private val lock: Any,
    private val input: ControlInputState,
    private val client: WebSocket.Factory,
    initialConnectionGeneration: Long = 0,
    initialSettingsGeneration: Long = 0,
    decoderCapabilities: suspend (Int, Int, Int) -> JSONObject = DecoderCapabilities::report,
) {
    private companion object {
        const val TAG = CONTROL_LOG_TAG
        const val RECONNECT_DELAY_MS = 2000L
    }

    private val activity = DisplayActivitySource()
    val displayActivityView: DisplayActivityView get() = activity
    val displayActivityUpdate get() = activity.update
    // Conflated wake hints belong to the control/UI adapter. Native permits
    // retain only the separate pure reader, never its UI subscriptions.
    private val activityHints = MutableStateFlow(activity.update)
    val displayActivityHints = activityHints.asStateFlow()
    var onDisplayActivityKnown: ((DisplayActivityUpdate) -> Unit)? = null

    @Volatile private var webSocket: WebSocket? = null
    private val connectionEpoch = ControlEpoch(initialConnectionGeneration)
    val connectionSnapshot get() = connectionEpoch.snapshot()
    fun isCurrentConnection(original: ControlNotice): Boolean = connectionEpoch.current(original)
    private var connectionWanted = false
    private val statistics = ControlStatistics()
    private var queueBudget = ControlCapacity.DEFAULT

    fun setQueueBudget(bytes: Int): Unit = synchronized(lock) {
        require(bytes in ControlCapacity.MIN..ControlCapacity.MAX)
        queueBudget = bytes
    }
    @Volatile private var isConnected = false
    private val authenticatedControl = MutableStateFlow(false)
    val controlConnected = authenticatedControl.asStateFlow()
    private val connection = MutableStateFlow(ControlConnection())
    val connectionState = connection.asStateFlow()
    private var reconnectJob: Job? = null
    private val greeting = ControlGreeting(input, ::enqueueGreeting)
    private val settings = ControlSettings(initialSettingsGeneration, connectionEpoch::snapshot, ::enqueueGreeting)

    val calibrating get() = greeting.calibrating
    val hostSettings get() = settings.hostSettings
    val isPenOnly get() = greeting.isPenOnly
    var onModeKnown: ((Boolean) -> Unit)?
        get() = greeting.onModeKnown
        set(value) { greeting.onModeKnown = value }
    var onStreamFormat: ((DecoderFormat?) -> Unit)?
        get() = greeting.onStreamFormat
        set(value) { greeting.onStreamFormat = value }
    var onSettingsRejected: ((RejectedStreamSettings) -> Unit)?
        get() = settings.onRejected
        set(value) { settings.onRejected = value }
    val settingsSnapshot get() = settings.snapshot
    fun isCurrentSettings(original: ControlNotice): Boolean = settings.current(original)

    /// Attachment token from the host, delivered through the protected ADB
    /// receiver or initial token Activity. The token store updates a running
    /// session without requiring another Activity launch. It must be the first
    /// socket message; otherwise the host closes the connection unanswered.
    private val routeSlot = DisplayRouteSlot(AdbDisplayRoutes.create())
    var routes: DisplayRoutes?
        get() = routeSlot.current
        set(value) = synchronized(lock) {
            routeSlot.change(value) { publish ->
                val restart = connectionWanted
                disconnect()
                publish()
                if (restart && routeSlot.current != null) connect()
            }
        }
    var token: String?
        get() = routeSlot.token
        set(value) = synchronized(lock) { routeSlot.token = value }
    // Protected by lock: bind authentication to this socket attempt, including
    // tokenless startup. Publishing replacement credentials cannot retarget it.
    private var connectionRoutes: DisplayRoutes? = null

    @Volatile private var pendingMode: JSONObject? = null

    /** Physical panel pixels and millimetres from the same display observation. */
    private data class PanelResolution(val width: Int, val height: Int, val widthMm: Int, val heightMm: Int) {
        fun message() = JSONObject().apply {
            put("type", "resolution")
            put("width", width)
            put("height", height)
            if (widthMm > 0 && heightMm > 0) {
                put("width_mm", widthMm)
                put("height_mm", heightMm)
            }
        }
    }

    // Keep the observation across reconnects. The last queued value belongs to the current socket.
    private var panelResolution: PanelResolution? = null
    private var queuedPanelResolution: PanelResolution? = null

    fun setNativeResolution(width: Int, height: Int, widthMm: Int = 0, heightMm: Int = 0): Unit = synchronized(lock) {
        if (width <= 0 || height <= 0) return@synchronized
        val physicalSizeKnown = widthMm > 0 && heightMm > 0
        panelResolution = PanelResolution(width, height,
            if (physicalSizeKnown) widthMm else 0, if (physicalSizeKnown) heightMm else 0)
        if (authenticatedControl.value) sendResolution()
    }

    private val scope = CoroutineScope(Dispatchers.IO + SupervisorJob())
    private val capabilities = ControlCapabilityReports(lock, scope, decoderCapabilities) { source, report ->
        if (webSocket === source && isConnected) enqueue(report)
    }

    private val wsListener = object : WebSocketListener() {
        override fun onOpen(webSocket: WebSocket, response: Response) {
            synchronized(lock) {
                if (isStale(webSocket)) return
                isConnected = true
                Log.i(TAG, "Connected")
                if (!sendAuthentication()) return
                if (!sendResolution()) return
                if (!settings.resend()) return
                flushPendingMode()
            }
        }

        override fun onMessage(webSocket: WebSocket, text: String) {
            synchronized(lock) {
                if (isStale(webSocket)) return
                // The host reports live stream/input metadata, requests decoder
                // capabilities and can reject unsupported settings changes.
                try {
                    val o = JSONObject(text)
                    receiveControl(webSocket, o)
                } catch (_: Exception) {}
            }
        }

        override fun onClosing(webSocket: WebSocket, code: Int, reason: String) {
            synchronized(lock) {
                if (isStale(webSocket)) return
                retireSocket(detach = false)
                webSocket.close(1000, null)
            }
        }

        override fun onClosed(webSocket: WebSocket, code: Int, reason: String) {
            synchronized(lock) {
                if (isStale(webSocket)) return
                retireSocket()
                scheduleReconnect()
            }
        }

        override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) {
            synchronized(lock) {
                if (isStale(webSocket)) return
                retireSocket()
                Log.w(TAG, "Connection failed: ${t.message}")
                scheduleReconnect()
            }
        }

        /**
         * A socket we already replaced or closed on purpose. Its closing
         * callbacks still arrive, and acting on them would undo what we just
         * did: after disconnect() they would schedule a reconnect in the
         * background, and during a token change they would flip isConnected
         * off and cancel the socket that replaced them.
         */
        private fun isStale(ws: WebSocket) = ws !== this@ControlSession.webSocket
    }

    // Process one original control message; hints do not grant authentication.
    private fun receiveControl(source: WebSocket, message: JSONObject) {
        if (message.optString("status") == "settings_rejected") { settings.reject(message); return }
        greeting.applyInput(message)
        if (source !== webSocket) return
        val activityChanged = receiveDisplayActivity(message) ?: return
        // Retire on a valid stop even if later unrelated metadata is malformed.
        if (activityChanged) notifyDisplayActivity()
        greeting.applyCalibration(message)
        settings.observe(message)
        capabilities.applyOffer(message)
        greeting.applyDecoder(message, settings.fallbackFps)
        capabilities.request(source, greeting.streamFormat)
        greeting.applyMode(message)
        acceptGreeting(source, message)
        // Fresh authentication can now admit otherwise eligible retained intent.
        if (activityChanged) notifyDisplayActivity()
    }
    private fun receiveDisplayActivity(message: JSONObject): Boolean? = try {
        activity.receive(message)
    } catch (failure: Exception) {
        Log.w(TAG, "Invalid original display activity; retiring control", failure)
        disconnect()
        null
    } finally { activityHints.value = activity.update }
    private fun notifyDisplayActivity() {
        try { onDisplayActivityKnown?.invoke(activity.update) }
        catch (_: Exception) { Log.w(TAG, "Display activity observer failed") }
    }

    private fun sendAuthentication(): Boolean {
        val currentToken = connectionRoutes?.token
        if (currentToken == null) {
            Log.w(TAG, "No session token yet — the host will send one")
            return true
        }
        return enqueue(JSONObject().apply {
            put("type", "auth")
            put("token", currentToken)
        })
    }

    private fun sendResolution(): Boolean {
        val panel = panelResolution ?: return true
        if (panel == queuedPanelResolution) return true
        if (!enqueue(panel.message())) return false
        queuedPanelResolution = panel
        return true
    }

    private fun flushPendingMode() {
        val message = pendingMode ?: return
        // Acceptance means queued, not a host acknowledgement. Preserve the
        // existing one-shot policy once accepted; rejected choices remain pending.
        if (enqueue(message)) pendingMode = null
    }

    private fun resetGreeting() {
        queuedPanelResolution = null
        settings.resetObservation()
        activity.close()
        activityHints.value = activity.update
        notifyDisplayActivity()
        greeting.resetInput()
        capabilities.reset()
        greeting.resetFormat()
        connection.value = ControlConnection()
        authenticatedControl.value = false
    }

    private fun acceptGreeting(source: WebSocket, message: JSONObject) {
        if (source !== webSocket || !isConnected || message.optString("status") != "connected") return
        if (!sendResolution()) return
        connection.value = ControlConnection(true, StreamTransport.from(message.optString("transport")))
        authenticatedControl.value = true
    }

    fun connect(): Unit = synchronized(lock) {
        connectionWanted = true
        // Idempotent: a second connect() must not leave the first socket
        // alive with its listener still flipping isConnected. onStart and a
        // token delivered through onNewIntent can both call this.
        if (isConnected) return@synchronized
        // A reconnect already scheduled by onClosed would open a second
        // socket next to this one; this call supersedes it.
        reconnectJob?.cancel()
        webSocket?.cancel()
        webSocket = null
        connectWebSocket()
    }

    private fun connectWebSocket(): Unit = synchronized(lock) {
        val selected = routeSlot.current ?: return@synchronized
        if (!connectionEpoch.acquire()) {
            connectionWanted = false
            isConnected = false
            resetGreeting()
            input.forgetTouches()
            Log.w(TAG, "Control session capacity reached; reopen Blent to reconnect")
            return@synchronized
        }
        resetGreeting()
        activity.replace()
        activityHints.value = activity.update
        input.reset()
        val previous = webSocket
        webSocket = null
        previous?.cancel()
        val request = Request.Builder()
            .url("ws://127.0.0.1:${selected.controlPort}")
            .build()
        connectionRoutes = selected
        webSocket = client.newWebSocket(request, wsListener)
    }

    private fun scheduleReconnect(): Unit = synchronized(lock) {
        reconnectJob?.cancel()
        if (!connectionEpoch.available()) return@synchronized
        val original = connectionEpoch.snapshot()
        reconnectJob = scope.launch {
            delay(RECONNECT_DELAY_MS)
            synchronized(lock) {
                if (connectionWanted && connectionEpoch.current(original) && !isConnected) {
                    connectWebSocket()
                }
            }
        }
    }

    fun sendConfig(bitrateKbps: Int?, fps: Int?): StreamOverrides? = synchronized(lock) {
        settings.send(StreamOverrides(bitrateKbps, fps))
    }

    fun clearConfig(): Unit = synchronized(lock) { settings.clear() }

    /**
     * Acknowledge a render callback while its receipt remains current. The host starts timing
     * when the encoded packet is ready. Its interval includes host queueing,
     * delivery, callback scheduling and the return path, excluding capture and encoding, without
     * either side needing a shared time base.
     */
    fun sendRendered(receipt: RenderAcknowledgement) {
        val original = connectionEpoch.snapshot()
        if (!isConnected) return
        val text = renderAckText(receipt.sequence, receipt.decodeMicros, receipt.decoder)
        val bytes = text.utf8Size()
        synchronized(lock) {
            if (connectionEpoch.current(original) && receipt.current() && connectionEpoch.current(original)) {
                currentSendSocket()?.let { sendPrepared(it, text, null, bytes) }
            }
        }
    }

    /**
     * Ask the host to switch between being a second screen and being a
     * graphics tablet. The host applies it and answers with its new mode, so
     * the UI follows [onModeKnown] rather than assuming this succeeded.
     */
    fun sendMode(penOnly: Boolean): Unit = synchronized(lock) {
        val msg = JSONObject().apply {
            put("type", "mode")
            put("pen_only", penOnly)
        }
        // Keep the latest choice until the transport accepts it. The host
        // remains authoritative after acceptance, so don't replay it forever.
        pendingMode = msg
        if (isConnected) flushPendingMode()
    }

    fun isControlConnected(): Boolean = isConnected

    // onOpen holds this monitor until auth and initial metadata are queued.
    // UI input and decoder acknowledgements must not overtake that handshake.
    fun sendWhenConnected(message: JSONObject, sampleTimeMs: Long? = null): Unit = synchronized(lock) {
        enqueue(message, sampleTimeMs)
    }

    fun sendTouchWhenConnected(message: TouchMessage, sampleTimeMs: Long?): Unit = synchronized(lock) {
        currentSendSocket()?.let { socket ->
            // Fixed keys and JSON numbers use one UTF-8 byte per character.
            val text = message.wireText()
            sendPrepared(socket, text, sampleTimeMs, text.length.toLong())
        }
    }

    private fun enqueueGreeting(message: JSONObject): Boolean = enqueue(message)

    // Caller holds the same lock as handshake, input translation and settings.
    private fun enqueue(message: JSONObject, sampleTimeMs: Long? = null): Boolean {
        val socket = currentSendSocket() ?: return false
        val text = message.toString()
        return sendPrepared(socket, text, sampleTimeMs)
    }

    private fun currentSendSocket(): WebSocket? = if (isConnected) webSocket else null

    private fun sendPrepared(
        socket: WebSocket, text: String, sampleTimeMs: Long?, encodedBytes: Long = 0,
    ): Boolean {
        val age = sampleTimeMs?.let { SystemClock.uptimeMillis() - it }
        val before = socket.queueSize()
        val bytes = if (encodedBytes == 0L) text.utf8Size() else encodedBytes
        val accepted = ControlCapacity.allows(before, bytes, queueBudget) && socket.send(text)
        statistics.record(accepted, before, socket.queueSize(), age)
        if (accepted) return true
        // A refused ordered event makes the whole gesture uncertain. Stop using
        // this socket, causing the host to release its controller's devices.
        // Never buffer/replay a partial stroke on a replacement connection.
        Log.w(TAG, "Control send rejected; reconnecting (queued_bytes=${socket.queueSize()})")
        retireSocket()
        input.forgetTouches()
        socket.cancel()
        scheduleReconnect()
        return false
    }

    fun statistics(): ControlStatisticsSnapshot = synchronized(lock) {
        statistics.snapshot(webSocket?.queueSize() ?: 0)
    }

    fun disconnect(): Unit = synchronized(lock) {
        if (webSocket != null) Log.i(TAG, "Control statistics: ${statistics()}")
        connectionWanted = false
        input.forgetTouches()
        reconnectJob?.cancel()
        retireSocket()?.close(1000, "Client closing")
    }

    /** Invalidate the current attempt under the input lock. Closing keeps the
     * socket identity installed until its terminal listener schedules retry. */
    private fun retireSocket(detach: Boolean = true): WebSocket? {
        val original = webSocket
        if (detach) webSocket = null
        connectionEpoch.revoke()
        isConnected = false
        resetGreeting()
        return original
    }
}
