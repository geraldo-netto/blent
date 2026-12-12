package com.blent.connection

import com.blent.MediaLocalConsent

import org.junit.Assert.*
import org.junit.Test

private class CameraPresentationRig {
    val model = ConnectionPresentation()
    val token = model.begin()
    val peer = ConnectionPeer.parse("cd".repeat(32))
    fun authenticate() {
        model.event(token, ConnectionWorkerEvent.Peer(cameraLease().connection, peer, false))
        model.event(token, ConnectionWorkerEvent.State(ConnectionWorkerPhase.AUTHENTICATED))
    }
    fun offered(pending: Boolean = false, owner: Long = 1): ConsentMediaOfferChoice {
        model.event(token, ConnectionWorkerEvent.MediaOffered(MediaOffer(cameraLease(owner), cameraProfile(), pending)))
        return checkNotNull(model.state.value.cameraOffer)
    }
    fun admitted(owner: Long = 1): ConsentMediaRouteChoice {
        model.event(token, ConnectionWorkerEvent.MediaRouteReady(cameraRoute(owner)))
        return checkNotNull(model.state.value.camera)
    }
}

class ConnectionCameraPresentationTest {
    @Test fun t941HigherOwnerMayChangeProfileWithoutStaleOfferBlockingIt() {
        val model = consentPresentation(ConnectionManagement.Resource.CAMERA); val ticket = cameraLease().connection
        model.offered(ticket, MediaOffer(cameraLease(), cameraProfile(), true))
        val next = cameraProfile().copy(width = 1280, height = 720)
        model.offered(ticket, MediaOffer(cameraLease(2), next, false))
        assertEquals(cameraLease(2), model.offer?.lease)
        assertEquals(next, model.offer?.offer?.profile)
        model.admitted(ticket, cameraRoute(3).copy(profile = cameraProfile().copy(lens = 0)))
        assertEquals(cameraLease(3), model.route?.lease)
    }
    @Test fun t941PermissionCallbacksNeedExactCurrentPublicationAndOriginalWorker() {
        val rig = CameraPresentationRig(); rig.authenticate(); val initial = rig.offered()
        val context = MediaLocalConsent(true, true)
        assertNull(rig.model.mediaPermission(rig.token, initial, true, context))
        val pending = rig.offered(true)
        assertNotSame(initial, pending); assertNull(rig.model.mediaChoice(rig.token, initial, context))
        assertEquals(ConnectionWorkerCommand.MediaPermission(cameraLease(), true, context),
            rig.model.mediaPermission(rig.token, pending, true, context))
        rig.offered(true); assertSame(pending, rig.model.state.value.cameraOffer)
        rig.offered(false); assertNull(rig.model.mediaPermission(rig.token, pending, true, context))
        val route = rig.admitted()
        assertEquals(ConnectionWorkerCommand.MediaChoice(cameraLease(), context), rig.model.mediaChoice(rig.token, route, context))
        assertNull(rig.model.mediaChoice(rig.token, ConsentMediaRouteChoice(route.route), context))
        val next = rig.model.begin(); rig.model.event(next, ConnectionWorkerEvent.Peer(cameraLease().connection, rig.peer, true))
        rig.model.event(next, ConnectionWorkerEvent.State(ConnectionWorkerPhase.AUTHENTICATED))
        rig.model.event(next, ConnectionWorkerEvent.MediaRouteReady(cameraRoute()))
        val replacement = checkNotNull(rig.model.state.value.camera)
        assertNotSame(route, replacement)
        assertNull(rig.model.mediaChoice(next, route, context)); assertNull(rig.model.mediaChoice(rig.token, replacement, context))
        rig.model.event(rig.token, ConnectionWorkerEvent.MediaClosed(cameraLease()))
        assertSame(replacement, rig.model.state.value.camera)
    }
    @Test fun t941CameraClosureIsIndependentAndClosedOwnersCannotReplay() {
        val rig = CameraPresentationRig(); rig.authenticate()
        rig.model.event(rig.token, ConnectionWorkerEvent.Display(displayRoute()))
        val display = rig.model.state.value.display
        val route = rig.admitted(2)
        rig.model.event(rig.token, ConnectionWorkerEvent.MediaClosed(cameraLease()))
        assertSame(route, rig.model.state.value.camera)
        val wrong = cameraLease(2).copy(connection = cameraLease().connection.copy(epoch = 2))
        rig.model.event(rig.token, ConnectionWorkerEvent.MediaClosed(wrong))
        assertSame(route, rig.model.state.value.camera)
        rig.model.event(rig.token, ConnectionWorkerEvent.MediaClosed(cameraLease(2)))
        assertNull(rig.model.state.value.camera); assertSame(display, rig.model.state.value.display)
        rig.model.event(rig.token, ConnectionWorkerEvent.MediaRouteReady(cameraRoute(2)))
        rig.model.event(rig.token, ConnectionWorkerEvent.MediaOffered(MediaOffer(cameraLease(2), cameraProfile(), true)))
        assertNull(rig.model.state.value.camera); assertNull(rig.model.state.value.cameraOffer)
        val next = rig.offered(true, 3)
        assertEquals(cameraLease(3), next.lease); assertSame(display, rig.model.state.value.display)
    }
    @Test fun t941StopRevokeEndedAndPeerChangesClearCameraImmediately() {
        for (action in 0..4) {
            val rig = CameraPresentationRig(); rig.authenticate(); val route = rig.admitted()
            when (action) {
                0 -> rig.model.stop(rig.token)
                1 -> rig.model.ended(rig.token, null)
                2 -> rig.model.revoke(rig.token, checkNotNull(rig.model.state.value.peer))
                3 -> rig.model.event(rig.token, ConnectionWorkerEvent.State(ConnectionWorkerPhase.CLOSING))
                4 -> rig.model.event(rig.token, ConnectionWorkerEvent.Pairing(cameraLease().connection, rig.peer))
            }
            assertNull(rig.model.state.value.camera); assertNull(rig.model.state.value.cameraOffer)
            assertNull(rig.model.mediaChoice(rig.token, route, MediaLocalConsent(true, true)))
            rig.model.retired(rig.token); assertNull(rig.model.state.value.camera)
        }
    }
    @Test fun t941ForeignAndUnauthenticatedMetadataCannotExposeCamera() {
        val rig = CameraPresentationRig()
        rig.model.event(rig.token, ConnectionWorkerEvent.MediaRouteReady(cameraRoute()))
        assertNull(rig.model.state.value.camera); rig.authenticate()
        val foreign = cameraLease().copy(connection = cameraLease().connection.copy(epoch = 2))
        rig.model.event(rig.token, ConnectionWorkerEvent.MediaOffered(MediaOffer(foreign, cameraProfile(), true)))
        rig.model.event(rig.token, ConnectionWorkerEvent.MediaRouteReady(cameraRoute().copy(lease = foreign)))
        assertNull(rig.model.state.value.camera); assertNull(rig.model.state.value.cameraOffer)
        val choice = rig.offered(true)
        val malformed = MediaOffer(cameraLease(), cameraProfile().copy(lens = 0), true)
        rig.model.event(rig.token, ConnectionWorkerEvent.MediaOffered(malformed))
        rig.model.event(rig.token, ConnectionWorkerEvent.MediaRouteReady(cameraRoute().copy(profile = malformed.profile)))
        assertSame(choice, rig.model.state.value.cameraOffer); assertNull(rig.model.state.value.camera)
        val random = java.util.Random(941)
        repeat(128) {
            val copy = ConsentMediaOfferChoice(choice.offer)
            assertNull(rig.model.mediaPermission(Any(), choice, random.nextBoolean(), MediaLocalConsent(true, true)))
            assertNull(rig.model.mediaPermission(rig.token, copy, true, MediaLocalConsent(true, true)))
        }
    }
}
