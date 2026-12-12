package com.blent.connection

import com.blent.MediaLocalConsent

internal class ConsentConsumerCommands(override val resource: ConnectionManagement.Resource) : ConnectionMediaConsumerCommands {
    init { require(resource in ConsentMediaLease.resources) }
    override fun stop(lease: ConnectionResourceLease): ConnectionWorkerCommand {
        ConnectionLocalLease.validate(lease, resource)
        return ConnectionWorkerCommand.MediaChoice(lease, MediaLocalConsent(false, false, false, false))
    }
    override fun retired(lease: ConnectionResourceLease): ConnectionWorkerCommand {
        ConnectionLocalLease.validate(lease, resource)
        return ConnectionWorkerCommand.MediaConsumerRetired(lease)
    }
}
