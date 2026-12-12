package com.blent.connection

import com.blent.MediaLocalConsent
import kotlinx.coroutines.*
import org.junit.Assert.*
import org.junit.Test

internal class AudioRuntimeRun : ConnectionRun, LocalMediaControl {
    val endpoints = ResourceEndpoints()
    val offers = mutableMapOf<ConnectionManagement.Resource, MediaOffer>()
    val routes = mutableMapOf<ConnectionManagement.Resource, MediaRoute>()
    val choices = mutableListOf<ConnectionWorkerCommand.MediaChoice>()
    val proofs = mutableListOf<ConnectionResourceLease>()
    var stopped = false
    var gone = false
    override fun display(): LocalDisplayRoute? = null
    override fun endpoints(): ConnectionEndpoints = endpoints
    override fun advance(now: Long) {}
    override fun stop(now: Long) { stopped = true }
    override fun failure(): Exception? = null
    override fun retired() = gone
    override fun terminationRequired() = false
    override fun offered(resource: ConnectionManagement.Resource) = offers[resource]
    override fun mediaRoute(resource: ConnectionManagement.Resource) = routes[resource]
    override fun pending(resource: ConnectionManagement.Resource): MediaPermissionRequest? = null
    override fun permissionResult(prompt: MediaPermissionRequest, granted: Boolean, choice: MediaLocalConsent, now: Long) = false
    override fun choose(lease: ConnectionResourceLease, choice: MediaLocalConsent, now: Long): Boolean {
        if (offers[lease.key.resource]?.lease != lease && routes[lease.key.resource]?.lease != lease) return false
        choices.add(ConnectionWorkerCommand.MediaChoice(lease, choice)); return true
    }
    override fun consumerRetired(lease: ConnectionResourceLease, now: Long): Boolean {
        if (routes[lease.key.resource]?.lease != lease || lease in proofs) return false
        proofs.add(lease)
        if (proofs.size == routes.size) gone = true
        return true
    }
}

class ConnectionAudioRuntimeTest {
    private val resources = listOf(ConnectionManagement.Resource.MICROPHONE, ConnectionManagement.Resource.SPEAKERS)
    @Test fun t989RuntimeForwardsOnlyOriginalCurrentAudioControlsAndPreservesLateCompletion() {
        val setup = RuntimeSetup().apply { offer() }; val run = AudioRuntimeRun()
        val runtime = ConnectionRuntimeOwner(setup, ConnectionRunFactory { run }, { 0 })
        for (resource in resources) {
            val route = audioRoute(resource)
            run.offers[resource] = MediaOffer(route.lease, route.profile)
            assertNull(runtime.offered(resource)); assertNull(runtime.mediaRoute(resource))
        }
        runtime.advance()
        for (resource in resources) {
            val route = audioRoute(resource); assertEquals(run.offers[resource], runtime.offered(resource))
            assertTrue(runtime.command(ConnectionWorkerCommand.MediaChoice(route.lease, MediaLocalConsent(true, true, true, false))))
            run.offers.remove(resource); run.routes[resource] = route
            assertNull(runtime.mediaRoute(resource)); run.endpoints.active.add(route.lease)
            assertSame(route, runtime.mediaRoute(resource)); assertNull(runtime.offered(resource))
            val foreign = route.lease.copy(connection = route.lease.connection.copy(epoch = 2))
            assertFalse(runtime.command(ConnectionWorkerCommand.MediaChoice(foreign, MediaLocalConsent(true, true, true, false))))
        }
        assertEquals(2, run.choices.size)
        setup.live = false; runtime.advance()
        for (resource in resources) {
            assertNull(runtime.offered(resource)); assertNull(runtime.mediaRoute(resource))
            assertFalse(runtime.command(ConnectionWorkerCommand.MediaChoice(audioLease(resource), MediaLocalConsent(true, true, true, false))))
            assertTrue(runtime.command(ConnectionWorkerCommand.MediaConsumerRetired(audioLease(resource))))
            assertFalse(runtime.command(ConnectionWorkerCommand.MediaConsumerRetired(audioLease(resource))))
        }
        assertTrue(run.stopped)
        val unsupported = RuntimeRig(); unsupported.start()
        assertNull(unsupported.owner.offered(resources.first())); assertNull(unsupported.owner.mediaRoute(resources.first()))
        assertFalse(unsupported.owner.command(ConnectionWorkerCommand.MediaConsumerRetired(audioLease())))
    }
    @Test fun t989ActorPublishesEachDirectionOnceAndRetainsOriginalCompletionAfterCancel() = runBlocking {
        val setup = RuntimeSetup().apply { offer() }; val run = AudioRuntimeRun()
        val events = java.util.concurrent.CopyOnWriteArrayList<ConnectionWorkerEvent>()
        for (resource in resources) {
            val route = audioRoute(resource); run.routes[resource] = route; run.endpoints.active.add(route.lease)
        }
        val worker = AndroidConnectionWorker(ConnectionWorkerSpec("usb", timerMs = 1), { _, _ -> object : ConnectionSetup by setup {
            override fun stop() { setup.stop(); setup.gone = true }
        } }, events::add, { 0 }, ConnectionRunFactory { run })
        val execution = async { worker.execute() }
        try {
            until { events.filterIsInstance<ConnectionWorkerEvent.MediaRouteReady>().size == 2 }
            delay(5); assertEquals(2, events.size)
            assertTrue(worker.command(ConnectionWorkerCommand.MediaChoice(audioLease(), MediaLocalConsent(true, true, true, false))))
            until { run.choices.size == 1 }; worker.cancel()
            until { events.filterIsInstance<ConnectionWorkerEvent.MediaClosed>().size == 2 }
            assertFalse(worker.command(ConnectionWorkerCommand.MediaChoice(audioLease(), MediaLocalConsent(true, true, true, false))))
            assertTrue(worker.command(ConnectionWorkerCommand.MediaConsumerRetired(audioLease(resources.first()))))
            until { run.proofs.size == 1 }; assertFalse(execution.isCompleted)
            assertTrue(worker.command(ConnectionWorkerCommand.MediaConsumerRetired(audioLease(resources.last()))))
            execution.await(); worker.retire()
            assertFalse(worker.command(ConnectionWorkerCommand.MediaConsumerRetired(audioLease())))
            assertEquals(2, run.proofs.size)
        } finally { run.gone = true; setup.gone = true; worker.cancel(); execution.cancel(); worker.retire() }
    }
    private suspend fun until(condition: () -> Boolean) { withTimeout(2000) { while (!condition()) delay(1) } }
    @Test fun t989RuntimeRejectsWrongDirectionSnapshotsBeforePublishingOriginalTarget() {
        val setup = RuntimeSetup().apply { offer() }; val run = AudioRuntimeRun()
        val mic = audioRoute(resources.first()); run.endpoints.active.add(mic.lease)
        run.routes[resources.last()] = mic
        run.offers[resources.last()] = MediaOffer(mic.lease, mic.profile)
        val runtime = ConnectionRuntimeOwner(setup, ConnectionRunFactory { run }, { 0 }); runtime.advance()
        assertNull("T989 requested speaker cannot publish microphone route", runtime.mediaRoute(resources.last()))
        assertNull("T989 requested speaker cannot publish microphone offer", runtime.offered(resources.last()))
    }
}
