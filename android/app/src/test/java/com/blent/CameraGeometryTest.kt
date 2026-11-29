package com.blent

import org.junit.Assert.*
import org.junit.Test

class CameraGeometryTest {
    private val native = CameraSize(640, 360)
    private val output = CameraSize(800, 450)

    @Test fun t1854DirectWinsEvenForAQualifiedScaledOutput() {
        val plan = CameraGeometry.select(output, 30, setOf(output), setOf(native), true, false)
        assertEquals(CameraGeometry(output, output), plan)
    }

    @Test fun t1854QualifiedPairsNeedBothNativeCapabilities() {
        for (size in listOf(CameraSize(320, 180), output, CameraSize(960, 540))) {
            for (fps in 5..30) {
                assertEquals(CameraGeometry(native, size),
                    CameraGeometry.select(size, fps, emptySet(), setOf(native), true, true))
            }
            assertNull(CameraGeometry.select(size, 30, emptySet(), emptySet(), true, true))
            assertNull(CameraGeometry.select(size, 30, emptySet(), setOf(native), false, true))
            assertNull(CameraGeometry.select(size, 30, emptySet(), setOf(native), true, false))
        }
    }

    @Test fun t1864MeasuredHdPairsPreserveNativePriorityAndRequireTheExactTexture() {
        val hd = CameraSize(1280, 720)
        val fullHd = CameraSize(1920, 1080)
        for ((source, target) in listOf(hd to fullHd, fullHd to hd)) {
            for (fps in 5..30) {
                assertEquals(CameraGeometry(target, target),
                    CameraGeometry.select(target, fps, setOf(target), setOf(source), true, true))
                assertEquals(CameraGeometry(source, target),
                    CameraGeometry.select(target, fps, emptySet(), setOf(source), true, true))
            }
            assertNull(CameraGeometry.select(target, 30, emptySet(), setOf(native), true, true))
            assertNull(CameraGeometry.select(target, 30, emptySet(), setOf(source), true, false))
            assertNull(CameraGeometry.select(target, 30, emptySet(), setOf(source), false, true))
        }
    }

    @Test fun t1854RejectsOutOfBoundsAndUnmeasuredPairs() {
        for (fps in listOf(Int.MIN_VALUE, 0, 4, 31, Int.MAX_VALUE)) {
            assertNull(CameraGeometry.select(native, fps, setOf(native), setOf(native), true, true))
        }
        for (width in listOf(-2, 0, 158, 159, 161, 1921, 1922, Int.MAX_VALUE)) {
            val invalid = CameraSize(width, 360)
            assertNull(CameraGeometry.select(invalid, 30, setOf(invalid), setOf(native), true, true))
        }
        for (height in listOf(-2, 0, 118, 119, 121, 1081, 1082, Int.MAX_VALUE)) {
            val invalid = CameraSize(640, height)
            assertNull(CameraGeometry.select(invalid, 30, setOf(invalid), setOf(native), true, true))
        }
        for (size in listOf(CameraSize(640, 480), CameraSize(832, 468), CameraSize(2560, 1440))) {
            assertNull(CameraGeometry.select(size, 30, emptySet(), setOf(native), true, true))
        }
        assertNull(CameraGeometry.select(native, 30, setOf(native), emptySet(), false, true))
    }
}
