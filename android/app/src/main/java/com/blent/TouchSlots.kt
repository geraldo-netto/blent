package com.blent

/** Connection-owned slot assignments in admission order. */
internal class TouchSlots {
    private val pointers = IntArray(10)
    private val slots = IntArray(10)
    private var count = 0

    fun find(id: Int): Int {
        val index = indexOf(id)
        return if (index >= 0) slots[index] else -1
    }

    fun assign(id: Int): Int {
        if (count == slots.size) return -1
        var occupied = 0
        for (index in 0 until count) {
            occupied = occupied or (1 shl slots[index])
        }
        val slot = occupied.inv().countTrailingZeroBits()
        pointers[count] = id
        slots[count] = slot
        count++
        return slot
    }

    fun remove(id: Int): Int {
        val index = indexOf(id)
        if (index < 0) return -1
        val slot = slots[index]
        pointers.copyInto(pointers, index, index + 1, count)
        slots.copyInto(slots, index, index + 1, count)
        count--
        return slot
    }

    /** Snapshot original slot order as ten four-bit values for reentrant release. */
    fun releaseOrder(): Long {
        var order = 0L
        for (index in 0 until count) {
            order = order or ((slots[index] + 1).toLong() shl (index * 4))
        }
        return order
    }

    fun clear() { count = 0 }

    private fun indexOf(id: Int): Int {
        for (index in 0 until count) {
            if (pointers[index] == id) return index
        }
        return -1
    }
}
