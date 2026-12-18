package com.blent

/** Bounded stereo interpolation; native counters and queue age use separate clocks. */
internal class AudioPlaybackQueue(targetMs: Int, private val clock: () -> Long) {
    private val budget = AudioBufferBudget(targetMs)
    private val blocks = ArrayDeque<PlaybackChunk>(budget.capacity)
    private val drift = AudioClockDrift()
    private var primed = false
    private var discontinuity = false
    private var lastTime = 0L
    private var offset = 0
    private var phase = 0L
    private var ppm = 0
    private var measured: Int? = null
    // The sole renderer borrows this array until its native write settles.
    // Offers, resets and pauses never mutate renderer scratch.
    private var correctionSamples: ShortArray? = null
    // One socket reader may be inside receive while the renderer clears the
    // queue. Its earlier read cannot reintroduce PCM from before focus loss.
    class FocusEpoch
    @Volatile var focusEpoch = FocusEpoch()
        private set
    @Synchronized fun pause() {
        focusEpoch = FocusEpoch()
        clear()
    }
    @Synchronized fun received(epoch: FocusEpoch, block: AudioBlock) {
        if (epoch === focusEpoch) insert(block)
    }

    /** Transfers PCM ownership to the queue; callers must not mutate it. */
    @Synchronized fun offer(block: AudioBlock) = insert(block)

    private fun insert(block: AudioBlock) {
        require(block.samples.size == 960)
        val now = advance()
        if (block.discontinuity) clear()
        if (drift.source.observe(block.clock, now)) { clear(); drift.source.observe(block.clock, now) }
        if (blocks.size == budget.capacity) dropOldest()
        blocks.addLast(PlaybackChunk(block.samples, now, block.discontinuity))
    }
    @Synchronized fun nativeClock(sample: AudioClockSample?) {
        val now = advance()
        if (drift.destination.observe(sample, now)) clear()
        try { measured = drift.correction(now); ppm = measured ?: 0 }
        catch (_: IllegalArgumentException) { clear() }
    }
    @Synchronized fun driftDescription(): String = measured?.let { "Native drift correction: $it ppm" }
        ?: "Native clock drift unmeasured (warming, reset or unavailable)"
    /** The sole renderer settles the returned write before polling for fresh samples. */
    @Synchronized fun poll(): PlaybackChunk? {
        advance()
        trimSurplus()
        if (!primed && blocks.size < budget.target) return null
        primed = true
        val step = 1_000_000L + ppm
        val end = phase + 480 * step
        val needed = (phase + 479 * step + 999_999) / 1_000_000 + 1
        if (blocks.size * 480 - offset < maxOf(needed, end / 1_000_000)) { clear(); return null }
        val at = blocks.first().at
        val result = PlaybackChunk(outputSamples(step), at, discontinuity)
        // The sole renderer flushes before writing this chunk. Its next epoch
        // restarts drift measurement without dropping the remaining fresh PCM.
        if (discontinuity) drift.destination.expectOutputFlush()
        consume((end / 1_000_000).toInt())
        phase = end % 1_000_000
        discontinuity = false
        return result
    }
    // Identity consumes the entire first block before poll returns. No remaining
    // queue entry may borrow this mutable array; fractional/offset paths copy.
    private fun outputSamples(step: Long): ShortArray =
        if (ppm == 0 && phase == 0L && offset == 0) blocks.first().samples else interpolate(step)

    private fun interpolate(step: Long): ShortArray {
        val samples = correctionSamples ?: ShortArray(960).also { correctionSamples = it }
        for (frame in 0 until 480) {
            val position = phase + frame * step
            val index = offset + (position / 1_000_000).toInt()
            interpolateStereo(samples, frame * 2, index, position % 1_000_000)
        }
        return samples
    }

    private fun interpolateStereo(samples: ShortArray, target: Int, index: Int, fraction: Long) {
        val block = index / 480
        val source = (index % 480) * 2
        val first = blocks[block].samples
        if (fraction == 0L) {
            samples[target] = first[source]
            samples[target + 1] = first[source + 1]
            return
        }
        val nextOffset = (source + 2) % 960
        val next = if (nextOffset == 0) blocks[block + 1].samples else first
        samples[target] = interpolateSample(first[source], next[nextOffset], fraction)
        samples[target + 1] = interpolateSample(first[source + 1], next[nextOffset + 1], fraction)
    }

    private fun interpolateSample(first: Short, next: Short, fraction: Long): Short =
        (first + (next - first) * fraction / 1_000_000).toShort()

    private fun consume(frames: Int) {
        offset += frames
        while (offset >= 480) { blocks.removeFirst(); offset -= 480 }
    }
    private fun dropOldest() {
        blocks.removeFirst(); offset = 0; phase = 0; discontinuity = true
    }
    // One extra 10 ms block absorbs jitter; a larger backlog returns to target
    // at the next consumer call, with one discontinuity and no new allocation.
    private fun trimSurplus() {
        if (blocks.size * 480 - offset > (budget.target + 1) * 480) {
            while (blocks.size > budget.target) dropOldest()
        }
    }
    @Synchronized fun clear() {
        blocks.clear(); primed = false; discontinuity = true
        offset = 0; phase = 0; ppm = 0; measured = null; drift.clear()
    }
    private fun advance(): Long {
        val now = clock()
        require(now >= lastTime) { "Audio clock moved backwards." }
        lastTime = now
        while (blocks.firstOrNull()?.let { now - it.at > budget.maxAgeMs } == true) {
            dropOldest(); primed = false
        }
        return now
    }
}
