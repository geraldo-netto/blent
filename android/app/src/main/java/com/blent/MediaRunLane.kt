package com.blent

import kotlinx.coroutines.CoroutineScope
import java.util.UUID

/** Owned by one binding on its media dispatcher. Generation and service tokens
 * gate callbacks. Only ResourceLane can prove retirement after admission. */
internal class MediaRunLane(
    scope: CoroutineScope,
    initialGeneration: Long,
    private val medium: String,
    private val service: (String?) -> Unit,
    private val report: (String) -> Unit,
) {
    private val generations = GenerationFence(initialGeneration)
    private val updates = LatestDispatch(scope) { report("Status update failed: ${it.message}") }
    private val resources = ResourceLane(scope, report)
    private var backgroundRun: String? = null
    private var serviceError: Exception? = null
    val backgroundRunning get() = backgroundRun != null
    val generationAvailable get() = generations.available()

    fun acquire(): Long {
        resources.checkAvailable()
        check(serviceError == null) { "Background cleanup incomplete: ${serviceError?.message}" }
        return checkNotNull(generations.acquire()) { "$medium generations exhausted" }
    }

    fun checkCurrent(revision: Long) {
        check(generations.current(revision)) { "$medium request no longer current" }
    }

    fun revoke() = generations.revoke()
    fun stopResources() = resources.stop()

    fun withClaim(authority: MediaConsumerAuthority?, setup: (MediaConsumerClaim?) -> Unit) {
        val claim = authority?.retain()
        check(authority == null || claim != null) { "$medium target no longer current" }
        try { setup(claim) }
        catch (failure: Exception) {
            claim?.retired(ResourceRetirement.NOT_STARTED)
            throw failure
        }
    }

    fun replace(
        revision: Long,
        claim: MediaConsumerClaim?,
        permission: () -> Boolean,
        create: ((String) -> Unit) -> LifecycleRun,
        workerStatus: (String) -> Unit,
        complete: (Exception?) -> Unit,
    ) {
        resources.replace({
            MediaConsumerRun(claim, permission) { create { text -> reportCurrent(revision, text, workerStatus) } }
        }, { failure ->
            if (generations.current(revision)) {
                generations.revoke()
                complete(failure)
            }
        }, { proof -> claim?.retired(proof) })
    }

    private fun reportCurrent(revision: Long, text: String, workerStatus: (String) -> Unit) {
        updates.submit { if (generations.current(revision)) workerStatus(text) }
    }

    fun stopTarget(authority: MediaConsumerAuthority?) {
        try { authority?.stop() }
        catch (failure: Exception) { report("$medium control failed: ${failure.message}") }
    }

    fun startBackground() {
        val run = UUID.randomUUID().toString()
        backgroundRun = run
        service(run)
    }

    fun stopBackground() {
        if (!backgroundRunning) return
        try {
            service(null)
            backgroundRun = null
            serviceError = null
        } catch (failure: Exception) {
            serviceError = failure
            report("Background cleanup incomplete: ${failure.message}")
        }
    }

    fun ownsBackground(run: String?): Boolean = run != null && backgroundRun == run

    fun cleanupStatus(prefix: String, includeBackground: Boolean): String? {
        val failure = resources.error ?: serviceError.takeIf { includeBackground }
        return failure?.let { "$prefix: ${it.message}" }
            ?: "Native cleanup stalled; replacement waiting.".takeIf { resources.stalled }
    }
}
