package com.blent.connection

/** Consent media event adapter for the shared change-only original publication owner. */
internal class ConsentMediaPublication(report: (ConnectionWorkerEvent) -> Unit) {
    private val publication = ConnectionMediaPublication<MediaOffer, MediaRoute>(
        { report(ConnectionWorkerEvent.MediaClosed(it)) },
        { report(ConnectionWorkerEvent.MediaOffered(it)) },
        { report(ConnectionWorkerEvent.MediaRouteReady(it)) },
    )
    fun update(offer: MediaOffer?, route: MediaRoute?) = publication.update(offer, route)
}
