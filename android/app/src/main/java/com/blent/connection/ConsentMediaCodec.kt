package com.blent.connection

import com.blent.MediaLocalConsent
import java.nio.ByteBuffer
import java.io.DataInputStream
import java.io.DataOutputStream

/** Private camera and audio control schema, independent of OS/player/capture implementations.
 * Fixed metadata only; no media content, recursive payloads or remote-selected address. */
internal object ConsentMediaCodec {
    internal fun lease(out: DataOutputStream, value: ConnectionResourceLease) {
        ConsentMediaLease.validate(value)
        out.writeByte(value.key.resource.wire)
        ConnectionAuthorityCodec.lease(out, value, value.key.resource)
    }
    private fun lease(input: DataInputStream): ConnectionResourceLease {
        val resource = when (input.readUnsignedByte()) {
            2 -> ConnectionManagement.Resource.CAMERA
            3 -> ConnectionManagement.Resource.MICROPHONE
            4 -> ConnectionManagement.Resource.SPEAKERS
            else -> error("Invalid consent media resource")
        }
        return ConnectionAuthorityCodec.lease(input, resource)
    }
    private fun choice(out: DataOutputStream, value: MediaLocalConsent) {
        out.writeBoolean(value.foreground); out.writeBoolean(value.permission)
        out.writeBoolean(value.enabled); out.writeBoolean(value.backgroundAllowed)
    }
    private fun choice(input: DataInputStream): MediaLocalConsent = MediaLocalConsent(
        ConnectionControlFields.bool(input), ConnectionControlFields.bool(input),
        ConnectionControlFields.bool(input), ConnectionControlFields.bool(input),
    )
    private fun profile(out: DataOutputStream, key: ConnectionManagement.Key, value: ConnectionManagement.MediaProfile) {
        val target = ByteBuffer.allocate(ManagementProfiles.profileBytes(key.resource))
        ManagementProfiles.writeProfile(target, key.resource, value)
        check(target.position() == target.capacity())
        out.write(target.array())
    }
    private fun profile(input: DataInputStream, key: ConnectionManagement.Key): ConnectionManagement.MediaProfile {
        val length = if (key.resource == ConnectionManagement.Resource.CAMERA) 13 else 4
        val body = ByteArray(32 + length); input.readFully(body, 32, length)
        return ManagementProfiles.decode(key, ByteBuffer.wrap(body)).profile as ConnectionManagement.MediaProfile
    }
    fun command(out: DataOutputStream, value: ConnectionWorkerCommand.ConsentMedia) {
        when (value) {
            is ConnectionWorkerCommand.MediaChoice -> { out.writeByte(6); lease(out, value.lease); choice(out, value.choice) }
            is ConnectionWorkerCommand.MediaConsumerRetired -> { out.writeByte(7); lease(out, value.lease) }
            is ConnectionWorkerCommand.MediaPermission -> {
                out.writeByte(8); lease(out, value.lease); out.writeBoolean(value.granted); choice(out, value.choice)
            }
        }
    }
    fun command(input: DataInputStream, code: Int): ConnectionWorkerCommand.ConsentMedia = when (code) {
        6 -> ConnectionWorkerCommand.MediaChoice(lease(input), choice(input))
        7 -> ConnectionWorkerCommand.MediaConsumerRetired(lease(input))
        8 -> ConnectionWorkerCommand.MediaPermission(lease(input), ConnectionControlFields.bool(input), choice(input))
        else -> error("Unknown consent media command")
    }
    fun event(out: DataOutputStream, value: ConnectionWorkerEvent.ConsentMedia) {
        when (value) {
            is ConnectionWorkerEvent.MediaOffered -> { out.writeByte(11); offered(out, value.offer) }
            is ConnectionWorkerEvent.MediaRouteReady -> { out.writeByte(12); route(out, value.route) }
            is ConnectionWorkerEvent.MediaClosed -> { out.writeByte(13); lease(out, value.lease) }
        }
    }
    fun event(input: DataInputStream, code: Int): ConnectionWorkerEvent.ConsentMedia = when (code) {
        11 -> ConnectionWorkerEvent.MediaOffered(offered(input))
        12 -> ConnectionWorkerEvent.MediaRouteReady(route(input))
        13 -> ConnectionWorkerEvent.MediaClosed(lease(input))
        else -> error("Unknown consent media event")
    }
    private fun offered(out: DataOutputStream, value: MediaOffer) {
        lease(out, value.lease); profile(out, value.lease.key, value.profile); out.writeBoolean(value.permissionRequired)
    }
    private fun offered(input: DataInputStream): MediaOffer {
        val lease = lease(input); return MediaOffer(lease, profile(input, lease.key), ConnectionControlFields.bool(input))
    }
    private fun route(out: DataOutputStream, value: MediaRoute) {
        lease(out, value.lease); out.writeInt(value.port); out.write(value.credential.bytes()); profile(out, value.lease.key, value.profile)
    }
    private fun route(input: DataInputStream): MediaRoute {
        val lease = lease(input); val port = input.readInt()
        val credential = ConnectionManagement.Credential(ByteArray(32).also(input::readFully))
        return MediaRoute(lease, credential, port, profile(input, lease.key))
    }
}
