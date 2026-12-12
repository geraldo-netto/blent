package com.blent

/** Application-owned attachment for one prompt broker. Original permission
 * actions carry portable request identity. Native retirement stays in bindings. */
internal class MediaActivityOwner<P : Any>(
    private val medium: String,
    private val prompts: LocalPermissionPrompts,
    private val pending: () -> P?,
    private val result: (Boolean, P) -> Unit,
    private val start: () -> Unit,
    private val stop: () -> Unit,
    private val retire: () -> Unit,
) {
    private var foreground = false
    private var closed = false
    private var action: LocalPermissionAction? = null

    fun attach(launch: (LocalPermissionPrompt) -> Boolean): LocalPermissionAttachment {
        check(!closed) { "$medium UI owner retired" }
        val identity = prompts.attach(launch)
        action = null
        foreground = true
        start()
        if (pending() != null) requestPermission()
        return identity
    }

    fun detach(identity: LocalPermissionAttachment): Boolean {
        if (!prompts.detach(identity)) return false
        action = null
        foreground = false
        stop()
        return true
    }

    fun requestPermission(): Boolean {
        val original = pending() ?: return false
        if (action?.let { prompts.owns(it) && it.current() } == true) return true
        val next = PermissionAction(original)
        action = next
        if (!closed && foreground && prompts.request(next)) return true
        if (action === next) action = null
        result(false, original)
        return false
    }

    private inner class PermissionAction(private val original: P) : LocalPermissionAction {
        override fun current() = action === this && !closed && foreground && pending() === original
        override fun complete(granted: Boolean) {
            if (!current()) return
            action = null
            result(granted, original)
        }
    }

    fun clear() {
        closed = true
        action = null
        foreground = false
        retire()
    }
}
