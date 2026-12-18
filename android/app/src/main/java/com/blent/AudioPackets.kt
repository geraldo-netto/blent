package com.blent

import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.concurrent.TimeUnit
import okio.BufferedSource

internal data class AudioBlock(val samples: ShortArray, val discontinuity: Boolean = false, val clock: AudioClockSample? = null)

/** Atomic, bounded receive state for one authenticated connection. */
internal class AudioPackets(private val generation: Long, private val direction: Int) {
    private var previousSequence = -1L
    private var previousTimestamp = 0L
    init { require(generation != 0L && direction in 1..2) }
    private val payload = ByteArray(960 * direction)
    private val pcm = ByteBuffer.wrap(payload).order(ByteOrder.LITTLE_ENDIAN).asShortBuffer()
    fun read(source: BufferedSource, admit: () -> Boolean): AudioBlock? {
        source.timeout().timeout(250, TimeUnit.MILLISECONDS).deadline(250, TimeUnit.MILLISECONDS)
        try {
            require(source.readLong() == generation) { "Stale audio session." }
            val sequence = source.readLong()
            val timestamp = source.readLong()
            checkFormat(source)
            val discontinuity = discontinuity(sequence, timestamp)
            val clock = AudioClockSample.fromCounters(source.readLong(), source.readLong(), source.readLong())
            source.readFully(payload)
            previousSequence = sequence
            previousTimestamp = timestamp
            // Consult focus after draining the complete frame. This read owns
            // the PCM bytes until it either copies them or discards them.
            return if (admit()) AudioBlock(decodeSamples(), discontinuity, clock) else null
        } finally { source.timeout().clearDeadline() }
    }
    private fun decodeSamples(): ShortArray {
        val samples = ShortArray(480 * direction)
        pcm.clear()
        pcm.get(samples)
        return samples
    }

    private fun checkFormat(source: BufferedSource) {
        require(source.readShort().toInt() == 960 * direction + 24 &&
            source.readByte().toInt() == direction && source.readByte().toInt() == 0) { "Invalid audio frame format." }
    }

    private fun discontinuity(sequence: Long, timestamp: Long): Boolean {
        require(sequence != -1L) { "Audio sequence exhausted." }
        if (previousSequence == -1L) {
            require(sequence == 0L)
            return false
        }
        require(java.lang.Long.compareUnsigned(sequence, previousSequence) > 0 &&
            java.lang.Long.compareUnsigned(timestamp, previousTimestamp) > 0) { "Replayed or reordered audio." }
        return sequence != previousSequence + 1
    }
}

internal data class PlaybackChunk(val samples: ShortArray, val at: Long, val discontinuity: Boolean)
