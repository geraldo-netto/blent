package com.blent

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.Flow

/** One application-owned pair of consent and capture observations. Withdrawal
 * clears this binding. Native release stays in its retirement lane. */
internal class MediaAccessObservation<O : MediaAccessOffer, E, T : MediaConsumerTarget<E>>(
    offers: Flow<O?>,
    captures: Flow<MediaConsumerPublication<T>?>,
    permission: () -> Boolean,
    useTarget: (T?) -> Unit,
    prompts: LocalPermissionPrompts,
    scope: CoroutineScope,
    target: (E, MediaConsumerAuthority, Any) -> T,
) {
    val policy = MediaConsentPolicy<O>(permission, prompts)
    private val consent = MediaConsentObservation(offers, policy, scope)
    private val consumer = MediaConsumerObservation(captures, policy.state, permission, useTarget, scope, target)

    fun retire() {
        consumer.retire()
        consent.retire()
    }
}
