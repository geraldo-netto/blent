package com.blent.connection

/** Consent media event adapter for the shared change-only original publication owner. */
internal fun consentMediaPublication(report: (ConnectionWorkerEvent) -> Unit) =
    ConnectionMediaPublication<MediaOffer, MediaRoute>(
        { report(ConnectionWorkerEvent.MediaClosed(it)) },
        { report(ConnectionWorkerEvent.MediaOffered(it)) },
        { report(ConnectionWorkerEvent.MediaRouteReady(it)) },
    )
