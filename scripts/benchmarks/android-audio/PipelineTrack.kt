package com.blent.benchmark
import com.blent.*
internal class PipelineTrack : OutputTrack {
    var checksum = 0L
    override fun play() {}
    override fun flush() {}
    override fun route(): Int? = null
    override fun description() = "CPU fixture"
    override fun close() {}
    override fun write(samples: ShortArray, offset: Int, count: Int): OutputWrite {
        checksum += samples[offset].toLong()
        return OutputWrite(count)
    }
}

internal fun pipelinePreferences(lowLatency: Boolean) = AudioPreferences(gain = 0, builtIn = false, speakerLowLatency = lowLatency)
