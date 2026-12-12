package com.blent

import androidx.activity.result.ActivityResultCaller
import androidx.activity.result.contract.ActivityResultContracts

/** Activity-owned SDK slot. Detach drops the application's launcher reference.
 * The SDK result still belongs to the original prompt until result or destroy. */
internal class ActivityPermissionSlot(
    activity: ActivityResultCaller,
    permission: String,
    private val attachOwner: ((LocalPermissionPrompt) -> Boolean) -> LocalPermissionAttachment,
    private val detachOwner: (LocalPermissionAttachment) -> Boolean,
    publish: (LocalPermissionPrompt, Boolean) -> Unit,
) {
    private val sdk = activity.registerForActivityResult(ActivityResultContracts.RequestPermission()) { launcher.complete(it) }
    private val launcher: LocalPermissionLauncher = LocalPermissionLauncher({ sdk.launch(permission) }, publish)
    private var attachment: LocalPermissionAttachment? = null

    fun attach() { attachment = attachOwner(launcher::launch) }

    fun detach() {
        attachment?.let(detachOwner)
        attachment = null
    }

    fun retire() {
        detach()
        launcher.retire()
    }
}
