package com.blent

import com.blent.benchmark.UsbPayload
import java.io.DataInputStream
import java.io.EOFException
import org.junit.Assert.*
import org.junit.Test

class UsbPayloadTest {
    @Test fun t2372_repeated_packets_borrow_one_allocation_and_detached_bytes_survive() {
        val payload = UsbPayload()
        val input = DataInputStream(ByteArray(1024) { it.toByte() }.inputStream())
        val allocations = java.util.IdentityHashMap<ByteArray, Boolean>()
        val detached = mutableListOf<ByteArray>()
        repeat(256) {
            val packet = payload.read(input, 4)
            allocations[packet] = true
            detached.add(packet.copyOfRange(0, 4))
        }
        assertEquals(1, allocations.size)
        detached.forEachIndexed { index, bytes ->
            assertArrayEquals(ByteArray(4) { (index * 4 + it).toByte() }, bytes)
        }
        assertThrows(EOFException::class.java) { payload.read(input, 1) }
        assertThrows(IllegalArgumentException::class.java) { payload.read(input, 8388609) }
    }
}
