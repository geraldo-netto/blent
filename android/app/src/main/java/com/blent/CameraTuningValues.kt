package com.blent

import okio.BufferedSink
import okio.BufferedSource

/** Independent bounded camera controls. No Android objects or native resource ownership. */
internal data class CameraSensorTuning(
    val exposureHundredths: Int = 0,
    val metering: Int = 0, // device / center
    val noise: Int = 0, // device / off / fast
    val flicker: Int = 0, // device / auto / 50 Hz / 60 Hz
    val facePriority: Boolean = false,
    val detail: Int = 0, // device / fast / off
) {
    fun validate() {
        require(exposureHundredths in -300..300)
        require(metering in 0..1 && noise in 0..2 && flicker in 0..3 && detail in 0..2)
    }
}
internal data class CameraTuningCommand(
    val revision: Long, val sensor: CameraSensorTuning,
    val bitrate: Int, val floor: Int, val adaptive: Boolean,
) {
    fun validate() {
        require(revision > 0)
        sensor.validate()
        require(bitrate in 256..20000 && floor in 256..20000)
    }
    companion object {
        fun read(input: BufferedSource): CameraTuningCommand = try {
            decode(input)
        } catch (error: IllegalArgumentException) {
            throw java.io.IOException("Invalid camera tuning command", error)
        }
        private fun decode(input: BufferedSource): CameraTuningCommand {
            val revision = input.readLong()
            val sensor = CameraSensorTuning(input.readShort().toInt(), input.readByte().toInt(),
                input.readByte().toInt(), input.readByte().toInt())
            val bitrate = input.readShort().toInt() and 65535
            val floor = input.readShort().toInt() and 65535
            val flags = input.readByte().toInt()
            require(flags in 0..11)
            val tuning = sensor.copy(facePriority = flags and 2 != 0, detail = flags shr 2)
            return CameraTuningCommand(revision, tuning, bitrate, floor, flags and 1 != 0).also { it.validate() }
        }
    }
}
internal data class CameraTuningCapabilities(
    val minimum: Int, val maximum: Int, val numerator: Int, val denominator: Int,
    val center: Boolean, val noiseMask: Int, val flickerMask: Int,
    val facePriority: Boolean = false,
    val detail: Boolean = false,
) {
    fun exposureSteps(value: Int): Int {
        if (value == 0) return 0
        require(numerator > 0 && denominator > 0) { "Exposure compensation unavailable" }
        val limit = 3L * denominator / numerator
        val lower = minimum.toLong().coerceIn(-limit, 0)
        val upper = maximum.toLong().coerceIn(0, limit)
        val centsNumerator = 100L * numerator
        val requested = value.toLong() * denominator
        require(requested in lower * centsNumerator..upper * centsNumerator) { "Exposure outside camera range" }
        val magnitude = ((kotlin.math.abs(requested) + centsNumerator / 2) / centsNumerator).toInt()
        return if (value < 0) -magnitude else magnitude
    }
    fun validate(value: CameraSensorTuning) {
        value.validate()
        exposureSteps(value.exposureHundredths)
        require(value.metering == 0 || center) { "Center metering unavailable" }
        require(!value.facePriority || (facePriority && value.metering == 0)) { "Face-priority metering unavailable or combined with center metering" }
        require(value.detail == 0 || detail) { "Edge processing unavailable" }
        require(noiseMask and (1 shl value.noise) != 0) { "Noise mode unavailable" }
        require(flickerMask and (1 shl value.flicker) != 0) { "Flicker mode unavailable" }
    }
    fun write(output: BufferedSink) {
        output.writeInt(minimum).writeInt(maximum).writeInt(numerator).writeInt(denominator)
        val flags = (if (facePriority) 1 else 0) or (if (detail) 2 else 0)
        output.writeByte(if (center) 1 else 0).writeByte(noiseMask).writeByte(flickerMask).writeByte(flags)
    }
}
