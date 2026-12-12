package com.blent

/** Constant-space admission. Dropping any reference invalidates dependent frames. */
internal class CameraFreshness(private val budgetUs: Long) {
    enum class Decision { SEND, DROP, REQUEST_SYNC }
    private var waiting = true
    private var requestedAt = -1L
    var dropped = 0L; private set

    init { require(budgetUs in 50_000..2_000_000) }

    /** A keyframe is eligible only before the original sync request expires. */
    fun checkDeadline(nowUs: Long) {
        require(nowUs >= 0)
        if (requestedAt < 0) return
        check(nowUs - requestedAt in 0L until 2_000_000L) { "Camera encoder did not produce a fresh keyframe" }
    }

    fun choose(ageUs: Long, keyframe: Boolean, nowUs: Long): Decision {
        require(ageUs >= 0 && nowUs >= 0)
        val eligible = ageUs < budgetUs && (!waiting || keyframe)
        if (!eligible) dropped++
        checkDeadline(nowUs)
        waiting = !eligible
        if (eligible) { requestedAt = -1; return Decision.SEND }
        if (requestedAt < 0) { requestedAt = nowUs; return Decision.REQUEST_SYNC }
        return Decision.DROP
    }
}
