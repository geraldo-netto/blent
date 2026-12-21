package com.blent

import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [27, 34])
class TabletResolutionTest {
    private val native = PanelPixels(1280, 800)
    private val smaller = PanelPixels(960, 600)

    private inner class Fixture {
        val owner = Any()
        var current = native
        var choices = listOf(native, smaller)
        var allows = true
        val writes = mutableListOf<PanelPixels?>()
        val updates = mutableListOf<Pair<Any, JSONObject>>()
        val binding = TabletResolution({ PanelInventory(current, choices) }, {
            writes.add(it)
            allows
        }, { sender, message -> updates.add(sender to message) })
        val latest get() = updates.last().second

        init {
            binding.link(TabletResolutionLink(owner))
            binding.focus(true)
        }

        fun request(id: Long, size: PanelPixels?, revision: Long = latest.getLong("revision")) =
            TabletResolutionLink(owner, TabletResolutionRequest(id, revision, size)).also(binding::link)
    }

    @Test fun t2846OnlyReadbackConfirmsARequestedMode() {
        val fixture = Fixture()
        val request = fixture.request(1, smaller)
        assertEquals(listOf(smaller), fixture.writes)
        assertEquals("pending", fixture.latest.getString("result"))
        fixture.binding.expire(request)
        assertEquals("unapplied", fixture.latest.getString("result"))
        fixture.current = smaller
        fixture.binding.observe()
        assertEquals("applied", fixture.latest.getString("result"))
        assertEquals(600, fixture.latest.getJSONObject("current").getInt("height"))
        fixture.request(2, null)
        assertTrue(fixture.latest.isNull("selected"))
        assertEquals("applied", fixture.latest.getString("result"))
    }

    @Test fun t2846StaleAndUnavailableChoicesLeaveTheWindowAlone() {
        val fixture = Fixture()
        fixture.choices = listOf(native)
        val old = fixture.latest.getLong("revision")
        fixture.binding.observe()
        fixture.request(1, native, old)
        fixture.request(2, smaller)
        fixture.binding.focus(false)
        fixture.request(3, native)
        assertEquals("rejected", fixture.latest.getString("result"))
        assertTrue(fixture.writes.isEmpty())
        fixture.binding.focus(true)
        fixture.allows = false
        fixture.request(4, native)
        assertEquals("rejected", fixture.latest.getString("result"))
        assertTrue(fixture.latest.isNull("selected"))
    }

    @Test fun t2846ReplacementClearsThePreferenceAndRetiresTheOldDeadline() {
        val fixture = Fixture()
        val original = fixture.request(1, smaller)
        fixture.binding.focus(false)
        assertEquals("unapplied", fixture.latest.getString("result"))
        fixture.binding.link(null)
        val replacement = Any()
        fixture.binding.link(TabletResolutionLink(replacement))
        fixture.binding.expire(original)
        assertSame(replacement, fixture.updates.last().first)
        assertFalse(fixture.latest.has("id"))
        assertEquals(listOf(smaller, null), fixture.writes)
    }

    @Test fun t2846WireSizesAndRequestIntegersAreBounded() {
        for (invalid in listOf(0, -1, 16385, Int.MAX_VALUE)) {
            assertNull(PanelPixels.checked(invalid, 100))
            assertNull(PanelPixels.checked(100, invalid))
        }
        assertEquals(PanelPixels(1, 16384), PanelPixels.checked(1, 16384))
        assertEquals(600, smaller.height)
        val request = JSONObject().put("id", 1).put("revision", 2)
        assertNull(TabletResolutionRequest.read(request))
        request.put("resolution", smaller.json())
        assertEquals(TabletResolutionRequest(1, 2, smaller), TabletResolutionRequest.read(request))
        request.put("resolution", JSONObject.NULL)
        assertEquals(TabletResolutionRequest(1, 2, null), TabletResolutionRequest.read(request))
        for (invalid in listOf("1", 0, -1, 0.1, JSONObject.NULL)) {
            assertNull(TabletResolutionRequest.read(request.put("id", invalid)))
        }
    }
}
