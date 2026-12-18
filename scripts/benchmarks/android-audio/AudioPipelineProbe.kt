package com.blent.benchmark

import android.content.Context
import android.media.AudioAttributes
import android.os.Build
import android.os.Debug
import android.os.SystemClock
import com.blent.*
import kotlinx.coroutines.runBlocking
import okio.Buffer
import org.json.JSONArray
import org.json.JSONObject

internal object AudioPipelineProbe {
    private fun allocated() = Debug.getRuntimeStat("art.gc.bytes-allocated")!!.toLong()
    private val focus = object : OutputFocus { override fun paused() = false; override suspend fun awaitReady() {}; override fun close() {} }

    fun writeFrame(buffer: Buffer, sequence: Long, pcm: ByteArray) {
        buffer.writeLong(7).writeLong(sequence).writeLong(sequence)
            .writeShort(24 + pcm.size).writeByte(2).writeByte(0)
            .writeLong(0).writeLong(0).writeLong(0).write(pcm)
    }

    fun measure(): JSONObject = runBlocking {
        val rows = JSONArray()
        for (mode in listOf("packet", "direct-parser-trial", "output")) {
            repeat(8) {
                val count = 500
                val payload = ByteArray(1920) { (it * 71).toByte() }
                val source = Buffer()
                repeat(count) { n -> writeFrame(source, n.toLong(), payload) }
                val reader = AudioPackets(7, 2)
                val direct = DirectAudioPackets(7, 2)
                val track = PipelineTrack()
                val output = AudioOutput(AudioBufferBudget(40), { track }, focus) { 0 }
                val samples = ShortArray(960) { (it * 71).toShort() }
                val bytes = allocated()
                val cpu = Debug.threadCpuTimeNanos()
                val start = System.nanoTime()
                var checksum = 0L
                repeat(count) {
                    when (mode) {
                        "packet" -> checksum += reader.read(source) { true }!!.samples[0]
                        "direct-parser-trial" -> checksum += direct.read(source) { true }!!.samples[0]
                        else -> check(output.write(samples, at = 0, discontinuity = false) == SpeakerWrite.Written)
                    }
                }
                val elapsed = System.nanoTime() - start
                val usedCpu = Debug.threadCpuTimeNanos() - cpu
                val usedBytes = allocated() - bytes
                rows.put(JSONObject().put("mode", mode).put("count", count).put("elapsed_ns", elapsed)
                    .put("cpu_ns", usedCpu).put("allocated_bytes", usedBytes).put("checksum", checksum + track.checksum))
                output.close()
            }
        }
        JSONObject().put("sdk", Build.VERSION.SDK_INT).put("fingerprint", Build.FINGERPRINT).put("pipeline_trials", rows)
    }

    /** Silent native AudioTrack only; no microphone permission or capture. */
    fun native(context: Context, lowLatency: Boolean = false): JSONObject = runBlocking {
        val native = AndroidSpeakerTrack(context, AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_MEDIA).build(),
            pipelinePreferences(lowLatency))
        val output = AudioOutput(AudioBufferBudget(40), { native }, focus, SystemClock::elapsedRealtime)
        try {
            output.start()
            val samples = ShortArray(960)
            val before = native.description()
            val bytes = allocated()
            val cpu = Debug.threadCpuTimeNanos()
            val start = System.nanoTime()
            repeat(100) {
                check(output.write(samples, at = SystemClock.elapsedRealtime(), discontinuity = false) == SpeakerWrite.Written)
            }
            val elapsed = System.nanoTime() - start
            val usedCpu = Debug.threadCpuTimeNanos() - cpu
            val usedBytes = allocated() - bytes
            JSONObject().put("sdk", Build.VERSION.SDK_INT).put("fingerprint", Build.FINGERPRINT)
                .put("count", 100).put("elapsed_ns", elapsed).put("cpu_ns", usedCpu).put("allocated_bytes", usedBytes)
                .put("before", before).put("after", native.description())
        } finally { output.close() }
    }
}
