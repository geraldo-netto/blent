package com.blent

import android.view.MotionEvent
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.Implementation
import org.robolectric.annotation.Implements
import org.robolectric.annotation.RealObject
import org.robolectric.shadow.api.Shadow
import org.robolectric.shadows.ShadowMotionEvent
import org.robolectric.util.ReflectionHelpers.ClassParameter

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [27, 34], shadows = [MoveClassificationTest.ObservedMotion::class])
class MoveClassificationTest {
    @Implements(MotionEvent::class)
    class ObservedMotion : ShadowMotionEvent() {
        @RealObject lateinit var event: MotionEvent
        val classified = mutableListOf<Int>()

        @Implementation
        protected fun getToolType(pointerIndex: Int): Int {
            classified.add(pointerIndex)
            return Shadow.directlyOn(event, MotionEvent::class.java, "getToolType",
                ClassParameter.from(Int::class.javaPrimitiveType, pointerIndex))
        }
    }

    private fun coordinates(count: Int) = Array(count) {
        MotionEvent.PointerCoords().apply { x = 30f; y = 40f; pressure = 0.5f }
    }

    private fun event(action: Int, vararg contacts: Pair<Int, Int>): MotionEvent {
        val properties = contacts.map { (id, type) ->
            MotionEvent.PointerProperties().apply {
                this.id = id
                toolType = type
            }
        }.toTypedArray()
        return MotionEvent.obtain(0, 10, action, contacts.size, properties, coordinates(contacts.size),
            0, 0, 1f, 1f, 0, 0, 0, 0)
    }

    private fun dispatch(motion: MotionTranslator, event: MotionEvent) {
        try {
            motion.handleMotionEvent(event, 100, 100)
        } finally {
            event.recycle()
        }
    }

    private fun twoContacts(motion: MotionTranslator) {
        val first = 3 to MotionEvent.TOOL_TYPE_FINGER
        val second = 17 to MotionEvent.TOOL_TYPE_FINGER
        dispatch(motion, event(MotionEvent.ACTION_DOWN, first))
        dispatch(motion, event(MotionEvent.ACTION_POINTER_DOWN or (1 shl MotionEvent.ACTION_POINTER_INDEX_SHIFT),
            first, second))
    }

    @Test fun t2597_eachMovePointerIsClassifiedOnceAndPalmsRetireBeforeSamples() {
        val rows = mutableListOf<Pair<JSONObject, Long?>>()
        val motion = MotionTranslator { row, at -> rows.add(row to at) }
        twoContacts(motion)
        rows.clear()
        val move = event(MotionEvent.ACTION_MOVE, 3 to MotionEvent.TOOL_TYPE_FINGER, 28 to MotionEvent.TOOL_TYPE_ERASER,
            17 to 5)
        val shadow = Shadow.extract<ObservedMotion>(move)
        move.addBatch(20, coordinates(3), 0)
        shadow.classified.clear()

        dispatch(motion, move)
        val expected = listOf("touch" to 3, "touch" to 2, "pen" to 2, "pen" to 2)
        assertEquals(expected, rows.map { (row, _) -> row.getString("type") to row.getInt("action") })
        assertEquals(listOf(1, 0), rows.take(2).map { (row, _) -> row.getInt("slot") })
        assertEquals(listOf(10L, 20L), rows.takeLast(2).map { (_, at) -> at })
        assertEquals(listOf(true, true), rows.takeLast(2).map { (row, _) -> row.getBoolean("eraser") })
        assertEquals("T2597 samples each pointer tool exactly once", listOf(0, 1, 2), shadow.classified)
    }

    @Test fun t2597_palmReleaseImmediatelyAppliesLivePenDisable() {
        val rows = mutableListOf<JSONObject>()
        lateinit var motion: MotionTranslator
        motion = MotionTranslator { row, _ ->
            rows.add(row)
            if (row.getInt("action") == 3) motion.setPenEnabled(false)
        }
        twoContacts(motion)
        rows.clear()
        val move = event(MotionEvent.ACTION_MOVE, 28 to MotionEvent.TOOL_TYPE_STYLUS, 17 to 5,
            3 to MotionEvent.TOOL_TYPE_FINGER)
        dispatch(motion, move)

        assertEquals(listOf("touch" to 3, "touch" to 2),
            rows.map { it.getString("type") to it.getInt("action") })
        assertEquals(listOf(1, 0), rows.map { it.getInt("slot") })
    }

    @Test fun t2597_oversizedSyntheticMotionKeepsOriginalPointerClassification() {
        val rows = mutableListOf<JSONObject>()
        val motion = MotionTranslator { row, _ -> rows.add(row) }
        val filler = Array(33) { it to MotionEvent.TOOL_TYPE_FINGER }
        filler[0] = 50 to 5
        filler[32] = 49 to MotionEvent.TOOL_TYPE_ERASER
        dispatch(motion, event(MotionEvent.ACTION_MOVE, *filler))
        val pen = rows.single()
        assertEquals("pen", pen.getString("type"))
        assertEquals(true, pen.getBoolean("eraser"))
    }

}
