package com.blent.connection

import com.blent.MediaLocalConsent

import kotlinx.coroutines.*
import org.junit.Assert.*
import org.junit.Test

internal class CameraRuntimeRun : ConnectionRun, LocalMediaControl {
    val endpoints = ResourceEndpoints()
    var offer: MediaOffer? = MediaOffer(cameraLease(), cameraProfile(), false)
    var route: MediaRoute? = null
    var prompt: MediaPermissionRequest? = null
    var stopped = false
    var advanced = false
    var gone = false
    val choices = ArrayList<MediaLocalConsent>()
    var replies = 0
    var proofs = 0
    override fun display(): LocalDisplayRoute? = null
    override fun endpoints(): ConnectionEndpoints = endpoints
    override fun advance(now: Long) { advanced = true }
    override fun stop(now: Long) { stopped = true }
    override fun failure(): Exception? = null
    override fun retired() = gone
    override fun terminationRequired() = false
    override fun offered(resource: ConnectionManagement.Resource) = offer?.takeIf { resource == ConnectionManagement.Resource.CAMERA }
    override fun mediaRoute(resource: ConnectionManagement.Resource) = route?.takeIf { resource == ConnectionManagement.Resource.CAMERA }
    override fun pending(resource: ConnectionManagement.Resource) = prompt?.takeIf { resource == ConnectionManagement.Resource.CAMERA }
    override fun choose(lease: ConnectionResourceLease, choice: MediaLocalConsent, now: Long): Boolean {
        if (lease != cameraLease()) return false
        choices.add(choice); return true
    }
    override fun permissionResult(prompt: MediaPermissionRequest, granted: Boolean, choice: MediaLocalConsent, now: Long): Boolean {
        if (prompt !== this.prompt) return false
        replies++; this.prompt = null; return true
    }
    override fun consumerRetired(lease: ConnectionResourceLease, now: Long): Boolean {
        if (!stopped || lease != cameraLease() || gone) return false
        proofs++; gone = true; return true
    }
}

class ConnectionCameraRuntimeTest {
    private suspend fun until(condition: () -> Boolean) { withTimeout(2000) { while (!condition()) delay(1) } }
    @Test fun t940ActorKeepsTerminalCaptureCleanupAfterCancellation() = runBlocking {
        val setup = RuntimeSetup().apply { offer() }; val run = CameraRuntimeRun()
        val worker = AndroidConnectionWorker(ConnectionWorkerSpec("usb", io = ConnectionRunLimits(100, 500), timerMs = 1),
            { _, _ -> object : ConnectionSetup by setup {
                override fun stop() { setup.stop(); setup.gone = true }
            } }, {}, { 0 }, ConnectionRunFactory { run })
        val execution = async { worker.execute() }
        try {
            until { run.advanced }; worker.cancel(); until { run.stopped }
            assertFalse(worker.command(ConnectionWorkerCommand.MediaChoice(cameraLease(), MediaLocalConsent(true, true))))
            assertTrue("Exact retained cleanup must reach the stopping actor",
                worker.command(ConnectionWorkerCommand.MediaConsumerRetired(cameraLease())))
            execution.await(); worker.retire(); assertEquals(1, run.proofs)
            assertFalse(worker.command(ConnectionWorkerCommand.MediaConsumerRetired(cameraLease())))
        } finally { run.gone = true; worker.cancel(); execution.await() }
    }
    private fun owner(setup: RuntimeSetup, run: ConnectionRun): ConnectionRuntimeOwner {
        setup.offer()
        return ConnectionRuntimeOwner(setup, ConnectionRunFactory { run }, { 0 }).also { it.advance() }
    }
    @Test fun t940RuntimeGuardsPendingAdmissionAndOpaquePermissionReplies() {
        val setup = RuntimeSetup(); val run = CameraRuntimeRun(); val runtime = owner(setup, run)
        assertEquals(run.offer, runtime.offered(ConnectionManagement.Resource.CAMERA)); assertNull(runtime.mediaRoute(ConnectionManagement.Resource.CAMERA))
        val choice = MediaLocalConsent(true, false)
        assertTrue(runtime.command(ConnectionWorkerCommand.MediaChoice(cameraLease(), choice)))
        assertEquals(listOf(choice), run.choices)
        val response = ConnectionWorkerCommand.MediaPermission(cameraLease(), true, MediaLocalConsent(true, true))
        assertFalse(runtime.command(response)); run.prompt = MediaPermissionRequest(cameraLease())
        assertFalse(runtime.command(response.copy(lease = cameraLease(2))))
        assertTrue(runtime.command(response)); assertEquals(1, run.replies)
        assertFalse(runtime.command(response)); assertEquals(1, run.replies)
        run.offer = null; run.route = cameraRoute()
        assertNull(runtime.offered(ConnectionManagement.Resource.CAMERA)); assertNull(runtime.mediaRoute(ConnectionManagement.Resource.CAMERA))
        run.endpoints.active.add(cameraLease()); assertEquals(run.route, runtime.mediaRoute(ConnectionManagement.Resource.CAMERA))
        val foreign = cameraLease().copy(connection = setup.ticket.copy(epoch = 2))
        run.route = cameraRoute().copy(lease = foreign); assertNull(runtime.mediaRoute(ConnectionManagement.Resource.CAMERA))
        run.offer = MediaOffer(foreign, cameraProfile(), false); assertNull(runtime.offered(ConnectionManagement.Resource.CAMERA))
        assertFalse(runtime.command(ConnectionWorkerCommand.MediaChoice(foreign, choice)))
    }
    @Test fun t940OriginalAuthorityLossStopsNewControlsButRetainsExactCleanup() {
        val setup = RuntimeSetup(); val run = CameraRuntimeRun(); val runtime = owner(setup, run)
        setup.live = false; assertNull(runtime.offered(ConnectionManagement.Resource.CAMERA)); assertTrue(run.stopped)
        assertNull(runtime.mediaRoute(ConnectionManagement.Resource.CAMERA))
        assertFalse(runtime.command(ConnectionWorkerCommand.MediaChoice(cameraLease(), MediaLocalConsent(true, true))))
        assertFalse(runtime.command(ConnectionWorkerCommand.MediaPermission(cameraLease(), true, MediaLocalConsent(true, true))))
        assertFalse(runtime.command(ConnectionWorkerCommand.MediaConsumerRetired(cameraLease(2))))
        assertTrue(runtime.command(ConnectionWorkerCommand.MediaConsumerRetired(cameraLease())))
        assertFalse(runtime.command(ConnectionWorkerCommand.MediaConsumerRetired(cameraLease())))
        assertEquals(1, run.proofs)
        val pending = ConnectionRuntimeOwner(RuntimeSetup(), ConnectionRunFactory { error("No admission") }, { 0 })
        assertFalse(pending.command(ConnectionWorkerCommand.MediaChoice(cameraLease(), MediaLocalConsent(true, true))))
        assertNull(pending.offered(ConnectionManagement.Resource.CAMERA)); assertNull(pending.mediaRoute(ConnectionManagement.Resource.CAMERA))
    }
    @Test fun t940BoundedForeignLeaseControlsNeverReachOriginalConsent() {
        val setup = RuntimeSetup(); val run = CameraRuntimeRun(); val runtime = owner(setup, run)
        val random = java.util.Random(940)
        run.prompt = MediaPermissionRequest(cameraLease())
        val choices = MediaLocalConsent(true, true)
        val counters = listOf(2L, Long.MAX_VALUE) + List(128) { (random.nextLong() and Long.MAX_VALUE).coerceAtLeast(2) }
        for (counter in counters) {
            val leases = listOf(cameraLease(counter), cameraLease().copy(connection = setup.ticket.copy(epoch = counter)))
            for (lease in leases) {
                assertFalse(runtime.command(ConnectionWorkerCommand.MediaChoice(lease, choices)))
                assertFalse(runtime.command(ConnectionWorkerCommand.MediaPermission(lease, true, choices)))
                assertFalse(runtime.command(ConnectionWorkerCommand.MediaConsumerRetired(lease)))
            }
        }
        assertTrue(run.choices.isEmpty()); assertEquals(0, run.replies); assertEquals(0, run.proofs)
        assertNotNull(run.prompt)
    }
    @Test fun t940LocalCompositionForwardsFocusedControlsAndRetainsCleanup() {
        val camera = CameraRuntimeRun()
        val resources = object : LocalConnectionResources, LocalMediaControl by camera {
            override fun advance(now: Long) { camera.advance(now) }
            override fun display(): LocalDisplayRoute? = null
            override fun stop(now: Long) { camera.stop(now) }
            override fun retired() = camera.retired()
            override fun quarantined() = false
        }
        val run = ConnectionLocalRun(RuntimeRun(), resources)
        assertEquals(camera.offer, run.offered(ConnectionManagement.Resource.CAMERA)); assertNull(run.mediaRoute(ConnectionManagement.Resource.CAMERA))
        val choice = MediaLocalConsent(true, true)
        assertTrue(run.choose(cameraLease(), choice, 0))
        val prompt = MediaPermissionRequest(cameraLease()); camera.prompt = prompt
        assertSame(prompt, run.pending(ConnectionManagement.Resource.CAMERA)); assertTrue(run.permissionResult(prompt, true, choice, 0))
        camera.route = cameraRoute(); assertEquals(camera.route, run.mediaRoute(ConnectionManagement.Resource.CAMERA))
        run.stop(1); assertNull(run.offered(ConnectionManagement.Resource.CAMERA)); assertNull(run.pending(ConnectionManagement.Resource.CAMERA)); assertNull(run.mediaRoute(ConnectionManagement.Resource.CAMERA))
        assertFalse(run.choose(cameraLease(), choice, 1)); assertFalse(run.permissionResult(prompt, true, choice, 1))
        assertTrue(run.consumerRetired(cameraLease(), 1))
    }
    @Test fun t940DisplayOnlyCompositionHasNoImplicitCameraControl() {
        val choice = MediaLocalConsent(true, true)
        val prompt = MediaPermissionRequest(cameraLease())
        val displayOnly = ConnectionLocalRun(RuntimeRun(), object : LocalConnectionResources {
            override fun advance(now: Long) {}
            override fun display(): LocalDisplayRoute? = null
            override fun stop(now: Long) {}
            override fun retired() = true
            override fun quarantined() = false
        })
        assertNull(displayOnly.offered(ConnectionManagement.Resource.CAMERA)); assertNull(displayOnly.mediaRoute(ConnectionManagement.Resource.CAMERA)); assertNull(displayOnly.pending(ConnectionManagement.Resource.CAMERA))
        assertFalse(displayOnly.choose(cameraLease(), choice, 0))
        assertFalse(displayOnly.permissionResult(prompt, true, choice, 0)); assertFalse(displayOnly.consumerRetired(cameraLease(), 0))
    }
    @Test fun t940ActorPublishesChangesAndRevokesCameraWhenAuthorityDisappears() = runBlocking {
        val setup = RuntimeSetup().apply { offer() }; val run = CameraRuntimeRun()
        val events = ArrayList<ConnectionWorkerEvent>()
        val worker = AndroidConnectionWorker(ConnectionWorkerSpec("usb", timerMs = 1),
            { _, _ -> object : ConnectionSetup by setup {
                override fun stop() { setup.stop(); setup.gone = true; run.gone = true }
            } }, events::add, { 0 }, ConnectionRunFactory { run })
        val execution = async { worker.execute() }
        try {
            until { events.isNotEmpty() }; assertEquals(ConnectionWorkerEvent.MediaOffered(run.offer!!), events.single())
            delay(5); assertEquals(1, events.size)
            run.offer = run.offer!!.copy(permissionRequired = true)
            until { events.size == 2 }; assertEquals(ConnectionWorkerEvent.MediaOffered(run.offer!!), events[1])
            run.offer = null; run.route = cameraRoute(); run.endpoints.active.add(cameraLease())
            until { events.size == 3 }; assertEquals(ConnectionWorkerEvent.MediaRouteReady(run.route!!), events[2])
            assertTrue(worker.command(ConnectionWorkerCommand.MediaChoice(cameraLease(), MediaLocalConsent(true, true))))
            until { run.choices.isNotEmpty() }; setup.live = false
            execution.await(); worker.retire(); assertEquals(ConnectionWorkerEvent.MediaClosed(cameraLease()), events.last())
            assertEquals(4, events.size)
        } finally { worker.cancel(); execution.await() }
    }
}
