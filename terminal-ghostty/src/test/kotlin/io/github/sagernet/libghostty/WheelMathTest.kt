package io.github.sagernet.libghostty

import org.junit.Assert.assertEquals
import org.junit.Test

class WheelMathTest {

    @Test
    fun `fractional stride keeps the remainder across small deltas`() {
        // 2.5 rows per notch: one row is not a notch, two rows are not, but
        // three rows are one with 0.5 rows left for the next event.
        assertEquals(0 to 1f, takeWheelNotches(1f, 2.5f, 4))
        assertEquals(0 to 2f, takeWheelNotches(2f, 2.5f, 4))
        assertEquals(1 to 0.5f, takeWheelNotches(3f, 2.5f, 4))
        assertEquals(1 to 1f, takeWheelNotches(3.5f, 2.5f, 4))
    }

    @Test
    fun `a fling that hits the cap drops the excess instead of queuing it`() {
        assertEquals(4 to 0f, takeWheelNotches(100f, 3f, 4))
    }

    @Test
    fun `negative deltas preserve sign and remainder`() {
        assertEquals(-1 to -0.5f, takeWheelNotches(-3f, 2.5f, 4))
    }

    @Test
    fun `mouse wheel path keeps its remainder too`() {
        assertEquals(0 to 2, takeMouseWheelNotches(2, 3, 4))
        assertEquals(1 to 0, takeMouseWheelNotches(3, 3, 4))
        assertEquals(1 to 1, takeMouseWheelNotches(4, 3, 4))
        assertEquals(4 to 0, takeMouseWheelNotches(100, 3, 4))
    }

    @Test
    fun `a program-owned pane carries rows beyond the cap instead of dropping them`() {
        // 40 rows in one event: 4 notches now, the other 28 rows next time.
        assertEquals(4 to 28, takeMouseWheelNotches(40, 3, 4, carryExcess = true))
        assertEquals(-4 to -28, takeMouseWheelNotches(-40, 3, 4, carryExcess = true))
        assertEquals(1 to 1, takeMouseWheelNotches(4, 3, 4, carryExcess = true))
    }

    @Test
    fun `a scrolled grid reports its row shift and a redraw reports none`() {
        val before = longArrayOf(1, 2, 3, 4, 5, 6, 7, 8)
        // Wheel down three rows: rows 4..8 are now at the top.
        assertEquals(3, estimateRowShift(before, longArrayOf(4, 5, 6, 7, 8, 9, 10, 11)))
        assertEquals(-2, estimateRowShift(before, longArrayOf(20, 21, 1, 2, 3, 4, 5, 6)))
        assertEquals(null, estimateRowShift(before, longArrayOf(31, 32, 33, 34, 35, 36, 37, 38)))
    }

    @Test
    fun `stride samples need movement in the wheel direction`() {
        assertEquals(1, wheelStrideSample(shiftRows = 6, notches = 6))
        assertEquals(3, wheelStrideSample(shiftRows = -15, notches = -5))
        assertEquals(1, wheelStrideSample(shiftRows = -1, notches = -1))
        assertEquals(null, wheelStrideSample(shiftRows = 0, notches = 6))
        assertEquals(null, wheelStrideSample(shiftRows = -6, notches = 6))
    }

    @Test
    fun `a mid-gesture shift bounds the stride from below`() {
        // Three notches sent, the first one answered with three rows.
        assertEquals(1, wheelStrideLowerBound(shiftRows = 3, notchesSent = 3))
        // Six rows for four notches sent: at least two rows per notch.
        assertEquals(2, wheelStrideLowerBound(shiftRows = 6, notchesSent = 4))
        assertEquals(3, wheelStrideLowerBound(shiftRows = -9, notchesSent = -3))
        assertEquals(null, wheelStrideLowerBound(shiftRows = 3, notchesSent = -3))
    }
}
