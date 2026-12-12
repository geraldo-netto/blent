package com.blent.connection

import java.io.File
import java.nio.file.Files
import java.nio.file.StandardCopyOption.ATOMIC_MOVE
import java.nio.file.StandardCopyOption.REPLACE_EXISTING
import kotlinx.serialization.json.*

/** One current hosted output-path contract, resolved before measured work starts. */
internal fun measurementOutput(path: String): File {
    val output = File(path).absoluteFile
    requireNotNull(output.parentFile) { "Output must name a file below a directory" }.mkdirs()
    return output
}

internal fun persistMeasurement(output: File, report: JsonElement) {
    val parent = requireNotNull(output.parentFile).toPath()
    val pending = Files.createTempFile(parent, ".blent-measurement-", ".pending")
    try {
        pending.toFile().writeText(report.toString())
        Files.move(pending, output.toPath(), ATOMIC_MOVE, REPLACE_EXISTING)
    } finally { Files.deleteIfExists(pending) }
}

internal fun <T> alternatingCases(cases: List<T>, trial: Int): List<T> =
    if (trial % 2 == 0) cases else cases.asReversed()

internal fun <T> runMeasurementTrials(
    output: File,
    rounds: Int,
    warmupRounds: Int,
    cases: (Int) -> Iterable<T>,
    wrap: (List<JsonObject>) -> JsonElement = ::JsonArray,
    started: (Int, T) -> Unit = { _, _ -> },
    completed: (Int, T) -> Unit,
    sample: (T) -> JsonObject,
) {
    val results = mutableListOf<JsonObject>()
    repeat(rounds) { trial ->
        for (case in cases(trial)) {
            started(results.size + 1, case)
            val row = sample(case)
            results.add(buildJsonObject {
                put("trial", trial)
                put("warmup", trial < warmupRounds)
                row.forEach { (key, value) -> put(key, value) }
            })
            persistMeasurement(output, wrap(results))
            completed(results.size, case)
        }
    }
}
