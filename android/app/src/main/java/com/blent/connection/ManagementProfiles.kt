package com.blent.connection

import com.blent.NfcWire
import java.nio.ByteBuffer
import com.blent.connection.ConnectionManagement.Audio
import com.blent.connection.ConnectionManagement.Camera
import com.blent.connection.ConnectionManagement.Capabilities
import com.blent.connection.ConnectionManagement.Commit
import com.blent.connection.ConnectionManagement.Credential
import com.blent.connection.ConnectionManagement.Display
import com.blent.connection.ConnectionManagement.Key
import com.blent.connection.ConnectionManagement.Message
import com.blent.connection.ConnectionManagement.Nfc
import com.blent.connection.ConnectionManagement.Offer
import com.blent.connection.ConnectionManagement.Prepared
import com.blent.connection.ConnectionManagement.Profile
import com.blent.connection.ConnectionManagement.Resource
import com.blent.connection.ConnectionManagement.ResultMessage
import com.blent.connection.ConnectionManagement.Revoke

/** Canonical profile bodies; no local transport address or implementation types. */
internal object ManagementProfiles {
    fun profileBytes(resource: Resource): Int = when (resource) {
        Resource.DISPLAY -> 0
        Resource.CAMERA -> 13
        Resource.MICROPHONE, Resource.SPEAKERS -> 4
        Resource.NFC -> 2
    }

    fun writeBody(target: ByteBuffer, message: Message) {
        when (message) {
            is Capabilities -> {
                require(message.mask in 0..ConnectionManagement.CAPABILITY_MASK)
                target.put(message.mask.toByte())
            }
            is Offer -> {
                message.credential.writeTo(target)
                writeProfile(target, message.key.resource, message.profile)
            }
            is Prepared, is Commit -> Unit
            is ResultMessage -> target.put(message.outcome.ordinal.toByte())
            is Revoke -> target.put(message.reason.ordinal.toByte())
        }
    }

    fun writeProfile(target: ByteBuffer, resource: Resource, profile: Profile) {
        when (profile) {
            Display -> require(resource == Resource.DISPLAY)
            is Nfc -> {
                require(resource == Resource.NFC)
                validateNfc(profile)
                target.putShort(profile.waitSeconds.toShort())
            }
            is Camera -> {
                require(resource == Resource.CAMERA)
                writeCamera(target, profile)
            }
            is Audio -> {
                require(resource == Resource.MICROPHONE || resource == Resource.SPEAKERS)
                writeAudio(target, profile)
            }
        }
    }

    private fun validateNfc(value: Nfc) {
        require(value.waitSeconds in NfcWire.MIN_WAIT_SECONDS..NfcWire.MAX_WAIT_SECONDS)
    }
    private fun validateCamera(value: Camera) {
        require(value.width in 160..1920 && value.width % 2 == 0)
        require(value.height in 120..1080 && value.height % 2 == 0)
        require(value.fps in com.blent.CameraRates.INVITED && value.lens in 0..1)
        require(value.bitrate in 256..20000 && value.minBitrate in 256..20000)
        require(value.freshnessMs in 50..2000)
    }
    private fun writeCamera(target: ByteBuffer, value: Camera) {
        validateCamera(value)
        val flags = (if (value.background) 1 else 0) or (if (value.adaptive) 2 else 0)
        target.putShort(value.width.toShort())
        target.putShort(value.height.toShort())
        target.put(value.fps.toByte())
        target.putShort(value.bitrate.toShort())
        target.putShort(value.minBitrate.toShort())
        target.putShort(value.freshnessMs.toShort())
        target.put(value.lens.toByte())
        target.put(flags.toByte())
    }
    private fun validateAudio(value: Audio) {
        require(value.processing in 1..2)
        require(value.bufferMs in 20..200 && value.bufferMs % 10 == 0)
    }
    private fun writeAudio(target: ByteBuffer, value: Audio) {
        validateAudio(value)
        target.put(value.processing.toByte())
        target.putShort(value.bufferMs.toShort())
        target.put(if (value.background) 1.toByte() else 0.toByte())
    }
    fun decode(key: Key, buffer: ByteBuffer): Offer {
        val credential = Credential(buffer)
        val profile = when (key.resource) {
            Resource.DISPLAY -> Display
            Resource.CAMERA -> readCamera(buffer)
            Resource.NFC -> Nfc(buffer.short.toInt() and 65535).also(::validateNfc)
            Resource.MICROPHONE, Resource.SPEAKERS -> readAudio(buffer)
        }
        return Offer(key, credential, profile)
    }
    private fun readCamera(buffer: ByteBuffer): Camera {
        val width = buffer.short.toInt() and 65535; val height = buffer.short.toInt() and 65535
        val fps = buffer.get().toInt() and 255; val bitrate = buffer.short.toInt() and 65535
        val minimum = buffer.short.toInt() and 65535; val freshness = buffer.short.toInt() and 65535
        val lens = buffer.get().toInt() and 255; val flags = buffer.get().toInt() and 255
        require(flags in 0..3)
        return Camera(width, height, fps, bitrate, minimum, freshness, lens, flags and 1 != 0, flags and 2 != 0)
            .also(::validateCamera)
    }
    private fun readAudio(buffer: ByteBuffer): Audio {
        val processing = buffer.get().toInt() and 255; val bufferMs = buffer.short.toInt() and 65535
        val background = buffer.get().toInt() and 255; require(background in 0..1)
        return Audio(processing, bufferMs, background != 0).also(::validateAudio)
    }
}
