package com.blent.connection

import kotlinx.serialization.json.*

private fun activeCues(owner: ActorOwner, count: Int, fps: Int): LongArray {
    val started = System.nanoTime()
    return LongArray(count) { index ->
        paceMeasurement(started, index, fps)
        owner.checkOwner()
        val latency = owner.probe.change(true, owner::checkOwner)
        if (index % 2048 == 2047) println("T1768 acknowledged ${index + 1}/$count original cues")
        latency
    }
}

internal fun activeActorSample(fps: Int, warmup: Int, events: Int): JsonObject {
    require(fps == 0 || fps == 60)
    require(warmup in 0..2000 && events in 1..10000)
    val origin = System.nanoTime()
    val clock = { (System.nanoTime() - origin) / 1_000_000 }
    ActorOwner("worker", 1000, true, clock, warmup + events).use { owner ->
        owner.start()
        activeCues(owner, warmup, fps)
        val counters = NativeCounters()
        val actorBefore = counters.read(owner.thread())
        val driverBefore = counters.read(Thread.currentThread())
        val advancesBefore = owner.probe.advances.get()
        val start = System.nanoTime()
        val latency = activeCues(owner, events, fps)
        val elapsed = System.nanoTime() - start
        val actorAfter = counters.read(owner.thread())
        val driverAfter = counters.read(Thread.currentThread())
        val advances = owner.probe.advances.get() - advancesBefore
        check(advances >= events)
        return buildJsonObject {
            put("fps", fps); put("events", events); put("warmup_events", warmup)
            put("advances", advances); put("elapsed_ns", elapsed)
            put("actor_cpu_ns", actorAfter.cpu - actorBefore.cpu)
            put("actor_allocated_bytes", checkNotNull(actorAfter.allocated) - checkNotNull(actorBefore.allocated))
            put("driver_cpu_ns", driverAfter.cpu - driverBefore.cpu)
            put("driver_allocated_bytes", checkNotNull(driverAfter.allocated) - checkNotNull(driverBefore.allocated))
            putJsonArray("latency_ns") { latency.forEach { add(it) } }
        }
    }
}

private fun activeReport(trials: List<JsonObject>) = buildJsonObject {
    put("scope", "Hosted current worker actor; one original cue at a time, no Android native work")
    put("trials", JsonArray(trials))
}

private fun activeTrial(fps: Int): JsonObject =
    activeActorSample(fps, if (fps == 0) 2000 else 32, if (fps == 0) 10000 else 120)

fun main(arguments: Array<String>) {
    require(arguments.size == 1)
    val output = measurementOutput(arguments.single())
    val rates = listOf(0, 60)
    runMeasurementTrials(output, 6, 1, { alternatingCases(rates, it) },
        wrap = ::activeReport,
        started = { trial, fps -> println("T1768 starting trial=$trial/12 fps=$fps") },
        completed = { count, _ -> println("T1768 completed $count/12 trials") },
        sample = ::activeTrial,
    )
}
