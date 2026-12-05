package dev.herdr.mobile.core.designsystem

import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.Color
import dev.herdr.mobile.core.model.AgentStatus
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ChipFlightsTest {
    private var now = 1_000L
    private val flights = ChipFlights { now }
    private val key = ChipFlightKeys.tab("w1:t3")
    private val home = Rect(40f, 500f, 140f, 540f)
    private val rail = Rect(300f, 180f, 410f, 220f)

    private fun launch(at: Long = now, tab: String = "w1:t3") = flights.launch(
        ChipFlightSource(
            key = ChipFlightKeys.tab(tab),
            bounds = home,
            label = "git",
            status = AgentStatus.IDLE,
            fill = Color.DarkGray,
            content = Color.LightGray,
            launchedAtMs = at,
        ),
    )

    @Test
    fun `the landing spot is reserved from launch and the flight starts on the first report`() {
        launch()
        assertTrue(flights.isInbound(key))
        assertTrue(flights.anyInbound)
        // Home keeps its chip until the copy is actually in the air.
        assertFalse(flights.isFlying(key))

        flights.land(key, rail, Color.Blue, Color.White)
        assertTrue(flights.isFlying(key))
        assertEquals(home, flights.source?.bounds)
        assertEquals(rail, flights.target?.bounds)
    }

    @Test
    fun `later reports retarget the flight`() {
        launch()
        flights.land(key, rail, Color.Blue, Color.White)
        val scrolled = rail.translate(-60f, 0f)
        flights.land(key, scrolled, Color.Blue, Color.White)
        assertEquals(scrolled, flights.target?.bounds)
    }

    @Test
    fun `another selected tab drops the launch`() {
        launch(tab = "w1:t1")
        flights.land(key, rail, Color.Blue, Color.White)
        assertNull(flights.source)
        assertFalse(flights.anyInbound)
        // And it is not claimed later either.
        flights.land(ChipFlightKeys.tab("w1:t1"), rail, Color.Blue, Color.White)
        assertNull(flights.source)
    }

    @Test
    fun `a stale launch does not fly`() {
        launch(at = now)
        now += ChipFlights.MAX_AGE_MS + 1
        assertFalse(flights.isInbound(key))
        flights.land(key, rail, Color.Blue, Color.White)
        assertNull(flights.source)
    }

    @Test
    fun `expiry only drops the launch it was armed for`() {
        launch()
        val first = flights.pendingLaunch!!
        now += 10
        launch()
        flights.expire(first)
        assertTrue(flights.anyInbound)
        flights.expire(flights.pendingLaunch!!)
        assertFalse(flights.anyInbound)
    }

    @Test
    fun `finishing frees both chips`() {
        launch()
        flights.land(key, rail, Color.Blue, Color.White)
        flights.finish()
        assertFalse(flights.isFlying(key))
        assertFalse(flights.isInbound(key))
        assertFalse(flights.anyInbound)
    }

    @Test
    fun `rect interpolation moves every edge`() {
        assertEquals(home, lerpRect(home, rail, 0f))
        assertEquals(rail, lerpRect(home, rail, 1f))
        assertEquals(Rect(170f, 340f, 275f, 380f), lerpRect(home, rail, 0.5f))
    }

    @Test
    fun `a launch during a flight supersedes it`() {
        launch()
        flights.land(key, rail, Color.Blue, Color.White)
        // Back and another tap within one spring.
        now += 200
        launch(tab = "w2:t2")
        val other = ChipFlightKeys.tab("w2:t2")
        assertTrue(flights.isInbound(other))
        flights.land(other, rail, Color.Blue, Color.White)
        assertTrue(flights.isFlying(other))
        assertFalse(flights.isFlying(key))
        assertFalse(flights.anyInbound && flights.pendingLaunch != null)
    }

    @Test
    fun `abort drops a flight in the air but keeps a fresh launch`() {
        launch()
        flights.land(key, rail, Color.Blue, Color.White)
        flights.abort()
        assertNull(flights.source)
        launch()
        flights.abort()
        assertTrue(flights.isInbound(key))
    }

    @Test
    fun `the launch is stamped on the flights clock`() {
        now = 5_000
        launch(at = 0)
        assertEquals(5_000L, flights.pendingLaunch?.launchedAtMs)
    }
}
