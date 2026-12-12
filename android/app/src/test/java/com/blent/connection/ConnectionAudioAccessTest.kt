package com.blent.connection

import com.blent.*
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.collect
import org.junit.Assert.*
import org.junit.Test

class ConnectionAudioAccessTest {
    private class Worker(val report: (ConnectionWorkerEvent) -> Unit) : ConnectionWorker {
        val release = CompletableDeferred<Unit>()
        val commands = mutableListOf<ConnectionWorkerCommand>()
        override suspend fun execute() = awaitCancellation()
        override fun cancel() {}
        override suspend fun retire() = release.await()
        override fun command(value: ConnectionWorkerCommand) = commands.add(value)
    }
    private class Rig(val resource: ConnectionManagement.Resource) : AutoCloseable {
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
        val workers = mutableListOf<Worker>()
        val binding = ConnectionBinding(scope, { _, report -> Worker(report).also { workers.add(it) } })
        val access = ConnectionAudioAccess(binding, resource)
        fun connect() : Worker {
            binding.connect(ConnectionWorkerSpec("test"))
            return workers.last().also {
                it.report(ConnectionWorkerEvent.Peer(audioLease(resource).connection, ConnectionPeer.parse("cd".repeat(32)), false))
                it.report(ConnectionWorkerEvent.State(ConnectionWorkerPhase.AUTHENTICATED))
            }
        }
        override fun close() { workers.forEach { it.release.complete(Unit) }; binding.disconnect(); scope.cancel() }
    }
    private val resources = listOf(ConnectionManagement.Resource.MICROPHONE, ConnectionManagement.Resource.SPEAKERS)
    private val context = MediaLocalConsent(true, true, true, false)
    @Test fun t985BothDirectionsKeepOriginalOfferIdentityButRequireExactPublication() {
        for (resource in resources) Rig(resource).use { rig ->
            val observed = mutableListOf<AudioAccessOffer?>()
            val observer = rig.scope.launch { rig.access.offers.collect { observed.add(it) } }
            try {
                assertNull(rig.access.project()); assertNull(rig.access.capture())
                val worker = rig.connect(); val route = audioRoute(resource)
                worker.report(ConnectionWorkerEvent.MediaOffered(MediaOffer(route.lease, route.profile)))
                val original = checkNotNull(rig.access.project())
                assertSame(original, rig.access.project()); assertFalse(original.admitted)
                assertEquals(if (resource == resources.first()) 1 else 2, original.direction)
                assertFalse(original.permissionRequired); assertFalse(original.authority.permissionResult(true, context))
                assertTrue(original.authority.update(context)); assertNull(rig.access.capture())
                worker.report(ConnectionWorkerEvent.MediaRouteReady(route))
                val admitted = checkNotNull(rig.access.project()); assertSame(original.owner, admitted.owner)
                assertTrue(admitted.admitted); assertFalse(original.authority.current())
                assertFalse(original.authority.update(context)); assertTrue(admitted.authority.update(context))
                assertSame(admitted, observed.last()); assertSame(admitted.owner, rig.access.capture()!!.owner)
                assertFalse(admitted.authority.permissionResult(false, context))
            } finally { observer.cancel() }
        }
    }
    @Test fun t2376QueuedMicrophoneOfferCannotWithdrawIntentFromItsCommittedRoute() {
        Rig(ConnectionManagement.Resource.MICROPHONE).use { rig ->
            val worker = rig.connect()
            val route = audioRoute(rig.resource)
            val prompts = LocalPermissionPrompts()
            val requests = mutableListOf<LocalPermissionPrompt>()
            prompts.attach { requests.add(it) }
            var granted = false
            val policy = MediaConsentPolicy<AudioAccessOffer>({ granted }, prompts)
            val consumer = MediaConsumerSelection({ policy.state.value }, { granted }, ::AudioConsumerTarget)
            fun publishOffer(needsPermission: Boolean): AudioAccessOffer {
                worker.report(ConnectionWorkerEvent.MediaOffered(MediaOffer(route.lease, route.profile, needsPermission)))
                return checkNotNull(rig.access.project())
            }

            val first = publishOffer(false)
            policy.observe(first)
            policy.foreground(true)
            assertTrue(policy.start(first))
            policy.observe(publishOffer(true))
            granted = true
            assertTrue(prompts.result(requests.single(), true))
            val prepared = publishOffer(false)
            worker.report(ConnectionWorkerEvent.MediaRouteReady(route))
            val admitted = checkNotNull(rig.access.project())
            assertSame(prepared.owner, admitted.owner)
            val commandsBefore = worker.commands.size
            policy.observe(prepared)
            assertNull(consumer.project(rig.access.capture()))
            assertEquals(commandsBefore, worker.commands.size)
            policy.observe(admitted)
            assertNotNull(consumer.project(rig.access.capture()))
            assertEquals(ConnectionWorkerCommand.MediaChoice(route.lease, context), worker.commands.last())
        }
    }

    @Test fun t985CaptureWithdrawalStaleMetadataAndSiblingEventsRemainIndependent() {
        for (resource in resources) Rig(resource).use { rig ->
            val observed = mutableListOf<MediaConsumerPublication<AudioConsumerTarget>?>()
            val observer = rig.scope.launch { rig.access.captures.collect { observed.add(it) } }
            try {
                val worker = rig.connect(); val route = audioRoute(resource)
                worker.report(ConnectionWorkerEvent.MediaRouteReady(route))
                val capture = checkNotNull(rig.access.capture())
                val sibling = if (resource == resources.first()) resources.last() else resources.first()
                worker.report(ConnectionWorkerEvent.MediaRouteReady(audioRoute(sibling)))
                worker.report(ConnectionWorkerEvent.MediaRouteReady(cameraRoute()))
                assertSame(capture.target, rig.access.capture()!!.target)
                assertSame(capture.owner, rig.access.capture()!!.owner)
                val replacement = route.copy(lease = audioLease(resource, 2), port = route.port + 1)
                worker.report(ConnectionWorkerEvent.MediaRouteReady(replacement))
                assertNull(rig.access.capture()); assertNull(observed.last())
                worker.report(ConnectionWorkerEvent.MediaClosed(route.lease))
                worker.report(ConnectionWorkerEvent.MediaClosed(replacement.lease))
                assertNull(rig.access.project()); assertNull(rig.access.capture())
            } finally { observer.cancel() }
        }
    }
    @Test fun t985ReplacementPeerNeverInheritsLocalConsentEvenWithIdenticalLeaseValues() {
        for (resource in resources) Rig(resource).use { rig ->
            val worker = rig.connect(); val route = audioRoute(resource)
            worker.report(ConnectionWorkerEvent.MediaOffered(MediaOffer(route.lease, route.profile)))
            val original = checkNotNull(rig.access.project())
            rig.binding.disconnect(); assertFalse(original.authority.current()); assertNull(rig.access.project())
            worker.release.complete(Unit)
            val replacement = rig.connect()
            replacement.report(ConnectionWorkerEvent.MediaOffered(MediaOffer(route.lease, (route.profile as ConnectionManagement.Audio).copy(background = true))))
            val next = checkNotNull(rig.access.project()); assertNotSame(original.owner, next.owner)
            assertTrue(next.backgroundRequested); assertFalse(original.authority.update(context))
            replacement.report(ConnectionWorkerEvent.MediaOffered(MediaOffer(audioLease(resource, 2), route.profile)))
            assertNotSame(next.owner, rig.access.project()!!.owner)
        }
    }
    @Test fun t985InvalidVisibilityResourceAndEveryConsentFlagStayInsideExactDirection() {
        for (resource in resources) Rig(resource).use { rig -> checkInvalid(rig) }
        for (resource in listOf(ConnectionManagement.Resource.DISPLAY, ConnectionManagement.Resource.CAMERA)) {
            Rig(resources.last()).use { rig -> assertThrows(IllegalArgumentException::class.java) { ConnectionAudioAccess(rig.binding, resource) } }
        }
    }
    private fun checkInvalid(rig: Rig) {
        val worker = rig.connect(); val route = audioRoute(rig.resource)
        worker.report(ConnectionWorkerEvent.MediaOffered(MediaOffer(route.lease, route.profile)))
        val view = rig.binding.state.value
        val foreign = ConnectionChoice(view.peer!!.ticket.copy(epoch = 2), view.peer.tablet)
        for (bad in listOf(view.copy(active = false), view.copy(authenticated = false), view.copy(peer = null), view.copy(peer = foreign))) {
            assertNull(rig.access.project(bad))
        }
        val offer = checkNotNull(rig.access.project())
        for (bits in 0..15) {
            val value = MediaLocalConsent(bits and 1 != 0, bits and 2 != 0, bits and 4 != 0, bits and 8 != 0)
            assertTrue(offer.authority.update(value))
            assertEquals(ConnectionWorkerCommand.MediaChoice(route.lease, value), worker.commands.last())
        }
    }
    @Test fun t997OriginalPermissionPublicationRoutesSdkResultOnlyToItsCurrentWorker() {
        Rig(ConnectionManagement.Resource.MICROPHONE).use { rig ->
            val route = audioRoute(rig.resource)
            val initial = MediaOffer(route.lease, route.profile)
            val choice = ConsentMediaOfferChoice(initial)
            assertFalse(rig.binding.mediaPermission(choice, true, context))
            val worker = rig.connect()
            worker.report(ConnectionWorkerEvent.MediaOffered(initial))
            val before = checkNotNull(rig.access.project())
            assertFalse(before.authority.permissionResult(true, context))
            worker.report(ConnectionWorkerEvent.MediaOffered(initial.copy(permissionRequired = true)))
            val offered = checkNotNull(rig.access.project())
            assertSame(before.owner, offered.owner); assertTrue(offered.permissionRequired)
            assertFalse(before.authority.permissionResult(true, context))
            for (granted in listOf(false, true)) {
                assertTrue(offered.authority.permissionResult(granted, context))
                assertEquals(ConnectionWorkerCommand.MediaPermission(route.lease, granted, context), worker.commands.last())
            }
            val current = checkNotNull(rig.binding.state.value.microphoneOffer)
            assertFalse(rig.binding.mediaPermission(ConsentMediaOfferChoice(current.offer), true, context))
            worker.report(ConnectionWorkerEvent.MediaRouteReady(route))
            assertFalse(rig.binding.mediaPermission(current, true, context))
            assertFalse(offered.authority.permissionResult(true, context))
            val admitted = checkNotNull(rig.access.project())
            assertFalse(admitted.permissionRequired); assertFalse(admitted.authority.permissionResult(true, context))
            rig.binding.disconnect(); worker.release.complete(Unit)
            val next = rig.connect()
            next.report(ConnectionWorkerEvent.MediaOffered(initial.copy(permissionRequired = true)))
            assertFalse(offered.authority.permissionResult(true, context))
            assertTrue(checkNotNull(rig.access.project()).authority.permissionResult(false, context))
        }
    }

    @Test fun t997SharedConsentKeepsExactSdkPromptAcrossMicrophoneMetadataAndFreshGrant() {
        Rig(ConnectionManagement.Resource.MICROPHONE).use { rig ->
            val worker = rig.connect(); val route = audioRoute(rig.resource)
            val prompts = LocalPermissionPrompts(); val sdk = mutableListOf<LocalPermissionPrompt>()
            prompts.attach { sdk.add(it); true }
            var allowed = false
            val policy = MediaConsentPolicy<AudioAccessOffer>({ allowed }, prompts)
            worker.report(ConnectionWorkerEvent.MediaOffered(MediaOffer(route.lease, route.profile)))
            val original = checkNotNull(rig.access.project()); policy.foreground(true); policy.observe(original)
            assertTrue(policy.start(original)); assertTrue(sdk.isEmpty())
            worker.report(ConnectionWorkerEvent.MediaOffered(MediaOffer(route.lease, route.profile, true)))
            val requested = checkNotNull(rig.access.project()); policy.observe(requested)
            assertEquals(1, sdk.size); assertTrue(policy.state.value.enabled)
            allowed = true
            assertTrue(prompts.result(sdk.single(), true))
            assertEquals(ConnectionWorkerCommand.MediaPermission(route.lease, true, context), worker.commands.last())
            assertFalse(prompts.result(sdk.single(), true)); assertTrue(policy.state.value.enabled)
            policy.stop(requested); policy.clear(); prompts.clear()
        }
    }
}
