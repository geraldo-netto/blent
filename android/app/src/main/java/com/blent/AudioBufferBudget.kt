package com.blent

/** One 10 ms jitter block fits above every accepted prefill target. */
internal class AudioBufferBudget(targetMs: Int) {
    init { require(targetMs in 20..200 && targetMs % 10 == 0) }
    val target = targetMs / 10
    val capacity = maxOf(20, target + 1)
    val maxAgeMs = capacity * 10L
}
