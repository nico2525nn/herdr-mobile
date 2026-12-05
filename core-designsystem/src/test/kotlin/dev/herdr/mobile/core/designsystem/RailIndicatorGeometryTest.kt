package dev.herdr.mobile.core.designsystem

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class RailIndicatorGeometryTest {

    @Test
    fun `re-anchoring keeps the pill where it was drawn`() {
        val drawn = IndicatorSpan(10f, 90f)
        val target = IndicatorSpan(120f, 170f)
        val delta = reanchorDeltas(drawn, target)
        // Target slot + delta == the span on screen before the switch: no jump.
        assertEquals(drawn.start, target.start + delta.start, 0f)
        assertEquals(drawn.end, target.end + delta.end, 0f)
    }

    @Test
    fun `the edge facing the target leads`() {
        assertTrue(endEdgeLeads(IndicatorSpan(0f, 50f), IndicatorSpan(100f, 140f)))
        assertFalse(endEdgeLeads(IndicatorSpan(100f, 140f), IndicatorSpan(0f, 50f)))
    }

    @Test
    fun `a fully visible chip needs no reveal scroll`() {
        assertEquals(0f, revealDelta(40f, 120f, viewport = 300f, margin = 24f), 0f)
    }

    @Test
    fun `a chip cut at the end scrolls in with the margin`() {
        assertEquals(44f, revealDelta(250f, 320f, viewport = 300f, margin = 24f), 0f)
    }

    @Test
    fun `a chip cut at the start scrolls back with the margin`() {
        assertEquals(-54f, revealDelta(-30f, 40f, viewport = 300f, margin = 24f), 0f)
    }

    @Test
    fun `a chip wider than the viewport aligns its start`() {
        assertEquals(76f, revealDelta(100f, 500f, viewport = 300f, margin = 24f), 0f)
    }
}
