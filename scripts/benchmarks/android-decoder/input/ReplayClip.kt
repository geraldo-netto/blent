package com.blent.benchmark

import java.io.DataInputStream
import java.io.EOFException
import java.io.File
import java.io.FileInputStream
import java.security.DigestInputStream
import java.security.MessageDigest

internal class ReplayClip(file: File) {
    val width: Int
    val height: Int
    val fps: Int
    val mime: String
    val config: ByteArray
    val frames: List<ByteArray>
    val sha256: String
    init {
        val digest = MessageDigest.getInstance("SHA-256")
        FileInputStream(file).use { raw ->
            val extent = raw.channel.size()
            require(extent in 1..(64L * 1024 * 1024))
            val input = DataInputStream(DigestInputStream(raw, digest))
            val version = input.readLong()
            require(version == 0x5553444230303032L)
            width = input.readInt(); height = input.readInt(); fps = input.readInt()
            require(width in 16..8192 && height in 16..8192 && fps in 1..90)
            val count = input.readInt()
            require(count in 1..600)
            mime = input.readUTF()
            require(mime in setOf("video/avc", "video/hevc", "video/x-vnd.on2.vp9", "video/av01"))
            val remaining = { extent - raw.channel.position() }
            config = packet(input, remaining, mime == "video/x-vnd.on2.vp9" || mime == "video/av01")
            frames = List(count) { packet(input, remaining) }
            require(remaining() == 0L && input.read() == -1)
        }
        sha256 = digest.digest().joinToString("") { "%02x".format(it) }
    }
    private fun packet(input: DataInputStream, remaining: () -> Long, allowEmpty: Boolean = false): ByteArray {
        val size = input.readInt()
        require(size in (if (allowEmpty) 0 else 1)..(8 * 1024 * 1024))
        if (size > remaining()) throw EOFException("Truncated replay packet")
        return ByteArray(size).also(input::readFully)
    }
}
