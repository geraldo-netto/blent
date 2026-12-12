package com.blent.connection

import java.io.File
import javax.net.ssl.SSLContext
import kotlinx.serialization.json.*

private const val LARGE = 65536
private const val PAIRS = 16
private const val WARM_PAIRS = 4

private class VmActivity {
    private val factory = Class.forName("java.lang.management.ManagementFactory")
    private val collectors = factory.getMethod("getGarbageCollectorMXBeans").invoke(null) as List<*>
    private val compiler = factory.getMethod("getCompilationMXBean").invoke(null)
    private val compilation = Class.forName("java.lang.management.CompilationMXBean").getMethod("getTotalCompilationTime")
    private val count = Class.forName("java.lang.management.GarbageCollectorMXBean").getMethod("getCollectionCount")

    fun collections(): Long = collectors.sumOf { (count.invoke(it) as Long).also { n -> check(n >= 0) } }
    fun compilationMs(): Long = compilation.invoke(compiler) as Long
}

private class LargeFrameControl(val connection: TunnelMeasurement, val io: MeasuredIo, private val sham: Boolean) {
    // Both original writers live for every block, including the 16 KiB scratch.
    private val writers = listOf(0, 16384).map { ConnectionFrameWriter(5000, ConnectionWritePolicy(it)) }
    private val payload = ByteArray(LARGE) { 7 }
    private val counters = NativeCounters()
    private val vm = VmActivity()
    private var sequence = 0L
    private fun ioCounts() = longArrayOf(io.completions, io.polls, io.waits, io.readyHints)


    fun block(mode: Int, fps: Int, pair: Int, position: Int): JsonObject {
        val time = LongArray(MEASUREMENT_FRAMES)
        val records = connection.records
        val collections = vm.collections()
        val compile = vm.compilationMs()
        val initialIo = ioCounts()
        val writer = writers[if (sham) 0 else mode]
        val before = measurementSnapshot(counters, io.threads)
        val start = System.nanoTime()
        repeat(time.size) { index ->
            paceMeasurement(start, index, fps)
            val frame = ConnectionFrame(ConnectionWire.Header(ConnectionWire.DATA, ConnectionWire.DISPLAY,
                1, 1, sequence++, LARGE, 0), payload, 0, LARGE)
            val begin = System.nanoTime()
            framedWrite(io, writer, frame)
            io.acknowledgement()
            time[index] = System.nanoTime() - begin
        }
        val elapsed = System.nanoTime() - start
        val delta = measurementDelta(counters, io.threads, before)
        return measurementResult(LARGE, fps, mode == 1, elapsed, delta, io, time, buildJsonObject {
            put("warmup", pair < WARM_PAIRS); put("trial", pair); put("position", position)
            put("sham", sham)
            val end = ioCounts()
            listOf("native_completions_including_ack", "driver_poll_calls", "driver_wait_calls",
                "ready_hints_observed").forEachIndexed { i, key -> put(key, end[i] - initialIo[i]) }
            put("gc_count", vm.collections() - collections)
            put("jit_ms", vm.compilationMs() - compile)
            put("tls_application_records", connection.records - records)
        })
    }
}

private fun runRate(output: File, rows: MutableList<JsonObject>, fps: Int, server: SSLContext, client: SSLContext, sham: Boolean) {
    TunnelMeasurement(server, client, { receiveMeasurementFrames(it, PAIRS * 2 * MEASUREMENT_FRAMES, LARGE) }).use { connection ->
        MeasuredIo(connection).use { io ->
            val control = LargeFrameControl(connection, io, sham)
            // Equal AB/BA pairs within both the warm and measured segments.
            val random = kotlin.random.Random(1762 + fps)
            val order = listOf(WARM_PAIRS, PAIRS - WARM_PAIRS).flatMap { count ->
                List(count) { it % 2 }.shuffled(random)
            }
            order.forEachIndexed { pair, first ->
                for (position in 0..1) {
                    rows.add(control.block(first xor position, fps, pair, position))
                    persistMeasurement(output, JsonArray(rows))
                    println("Completed ${rows.size}/64 fixed-connection blocks")
                }
            }
        }
    }
}

fun main(arguments: Array<String>) {
    require(arguments.size == 3)
    val sham = arguments[2].toBooleanStrict()
    val output = measurementOutput(arguments[0])
    val server = measurementTls(File(arguments[1]), "host", "tablet")
    val client = measurementTls(File(arguments[1]), "tablet", "host")
    val rows = mutableListOf<JsonObject>()
    for (fps in listOf(0, 60)) runRate(output, rows, fps, server, client, sham)
}
