package com.blent

import kotlinx.coroutines.delay
import kotlinx.coroutines.ensureActive
import kotlin.coroutines.coroutineContext

/** Counts/offsets use signed PCM samples; stereo writes contain complete pairs. */
internal data class OutputWrite(val samples: Int, val dead: Boolean = false)
internal interface OutputTrack : AutoCloseable {
    fun play()
    fun flush()
    /** Nonblocking borrow for this call only; never retain or mutate samples. */
    fun write(samples: ShortArray, offset: Int, count: Int): OutputWrite
    fun route(): Int?
    fun clockSample(): AudioClockSample? = null
    fun description(): String
}
internal interface OutputFocus : AutoCloseable {
    fun paused(): Boolean
    /** A transient loss stays paused until the renderer has discarded queued
     * samples and flushed native output. Only that renderer acknowledges the
     * loss here. Permanent loss/closure must fail the cancellable wait. */
    suspend fun awaitReady()
}
internal enum class SpeakerWrite { Written, Reset, Paused }
internal interface SpeakerDevice : AutoCloseable {
    val paused: Boolean
    suspend fun awaitReady()
    fun start()
    fun clockSample(): AudioClockSample? = null
    fun description(): String
    /** The renderer retains these samples until this possibly partial write settles. */
    suspend fun write(samples: ShortArray, at: Long, discontinuity: Boolean): SpeakerWrite
}

/** Portable playback policy. Native operations and the monotonic clock are adapters. */
internal class AudioOutput(private val budget: AudioBufferBudget, private val open: () -> OutputTrack, private val focus: OutputFocus,
    private val clock: () -> Long) : SpeakerDevice {
    private var track: OutputTrack? = null
    private var closed = false
    private var nativePaused = true
    /** Admitted for the whole session; recreation never admits another route (T1970). */
    private val route = AudioRoute()
    init { try { track = open() } catch (error: Exception) { focus.close(); throw error } }
    override val paused get() = focus.paused()
    override fun start() { check(!closed); synchronizeFocus() }
    override suspend fun awaitReady() {
        check(!closed)
        synchronizeFocus()
        focus.awaitReady()
    }
    override fun description() = checkNotNull(track).description()
    override fun clockSample() = checkNotNull(track).clockSample()?.copy(epoch = clockEpoch)
    private var clockEpoch = 1L
    private fun synchronizeFocus(): Boolean {
        val pause = paused
        if (pause != nativePaused) {
            if (pause) { checkNotNull(track).flush(); clockEpoch = nextOutputEpoch(clockEpoch) } else checkNotNull(track).play()
            nativePaused = pause
        }
        return pause
    }
    override suspend fun write(samples: ShortArray, at: Long, discontinuity: Boolean): SpeakerWrite {
        check(!closed)
        require(samples.size == 960 && at >= 0)
        if (synchronizeFocus()) return SpeakerWrite.Paused
        if (discardExpired(at, clock())) return SpeakerWrite.Reset
        if (discontinuity) flush()
        return transfer(samples, at)
    }
    private fun discardExpired(at: Long, now: Long): Boolean {
        check(now >= at) { "Audio clock moved backwards." }
        if (now - at <= budget.maxAgeMs) return false
        flush()
        return true
    }
    private suspend fun transfer(samples: ShortArray, at: Long): SpeakerWrite {
        val began = clock()
        var offset = 0
        while (offset < samples.size) {
            coroutineContext.ensureActive()
            if (synchronizeFocus()) return SpeakerWrite.Paused
            if (discardExpired(at, checkWriteDeadline(began))) return SpeakerWrite.Reset
            val native = checkNotNull(track)
            route.observe(native.route())
            val result = native.write(samples, offset, samples.size - offset)
            if (result.dead) { require(result.samples == 0); return recreate() }
            require(result.samples in 0..(samples.size - offset) && result.samples % 2 == 0) { "Invalid native speaker write." }
            offset += result.samples
            if (result.samples == 0) delay(2)
        }
        return SpeakerWrite.Written
    }
    private fun checkWriteDeadline(began: Long): Long {
        val now = clock()
        check(now >= began) { "Audio clock moved backwards." }
        check(now - began < 250) { "Speaker playback stalled." }
        return now
    }
    private fun flush() {
        clockEpoch = nextOutputEpoch(clockEpoch)
        checkNotNull(track).flush()
        nativePaused = true
        synchronizeFocus()
    }
    private fun recreate(): SpeakerWrite {
        retireTrack()
        track = open(); nativePaused = true
        clockEpoch = nextOutputEpoch(clockEpoch)
        synchronizeFocus()
        return SpeakerWrite.Reset
    }
    private fun retireTrack() {
        val owned = track; track = null
        owned?.close()
    }
    override fun close() {
        if (closed) return
        closed = true
        try { retireTrack() } finally { focus.close() }
    }
}
