package dev.herdr.mobile.feature.terminal

import androidx.compose.animation.core.tween
import androidx.compose.runtime.MonotonicFrameClock
import dev.herdr.mobile.core.model.Pane
import dev.herdr.mobile.core.model.SessionSnapshot
import dev.herdr.mobile.core.model.Tab
import dev.herdr.mobile.core.model.Workspace
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.delay
import kotlinx.coroutines.plus
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class TerminalSwitchTransitionTest {

    private fun pane(ws: String, tab: String, id: String) = Pane(id = id, tabId = tab, workspaceId = ws)

    private val snapshot = SessionSnapshot(
        revision = 1,
        seq = 1,
        workspaces = listOf(
            Workspace(
                id = "w1",
                label = "api",
                tabs = listOf(
                    Tab(id = "w1:t1", workspaceId = "w1", panes = listOf(pane("w1", "w1:t1", "p1"))),
                    Tab(
                        id = "w1:t2",
                        workspaceId = "w1",
                        panes = listOf(pane("w1", "w1:t2", "p2"), pane("w1", "w1:t2", "p3")),
                    ),
                ),
            ),
            Workspace(
                id = "w2",
                label = "web",
                tabs = listOf(Tab(id = "w2:t1", workspaceId = "w2", panes = listOf(pane("w2", "w2:t1", "p4")))),
            ),
        ),
    )

    private fun target(ws: String, tab: String, pane: String) = TerminalTarget(ws, tab, pane)

    @Test
    fun `a later tab, pane or workspace moves forward and an earlier one back`() {
        assertEquals(1, switchDirection(snapshot, target("w1", "w1:t1", "p1"), target("w1", "w1:t2", "p2")))
        assertEquals(-1, switchDirection(snapshot, target("w1", "w1:t2", "p2"), target("w1", "w1:t1", "p1")))
        assertEquals(1, switchDirection(snapshot, target("w1", "w1:t2", "p2"), target("w1", "w1:t2", "p3")))
        assertEquals(-1, switchDirection(snapshot, target("w1", "w1:t2", "p3"), target("w1", "w1:t2", "p2")))
        // The workspace decides even when the new tab sits earlier in its rail.
        assertEquals(1, switchDirection(snapshot, target("w1", "w1:t2", "p3"), target("w2", "w2:t1", "p4")))
    }

    @Test
    fun `unknown order fades without a direction`() {
        assertEquals(0, switchDirection(null, target("w1", "w1:t1", "p1"), target("w1", "w1:t2", "p2")))
        assertEquals(0, switchDirection(snapshot, target("gone", "x", "y"), target("w1", "w1:t2", "p2")))
        assertEquals(0, switchDirection(snapshot, target("w1", "gone", "y"), target("w1", "w1:t2", "p2")))
    }

    /** Frames every 16ms of virtual time, so springs and tweens run under runTest. */
    private class TestFrameClock(private val scope: TestScope) : MonotonicFrameClock {
        override suspend fun <R> withFrameNanos(onFrame: (frameTimeNanos: Long) -> R): R {
            delay(16)
            return onFrame(scope.testScheduler.currentTime * 1_000_000)
        }
    }

    private fun TestScope.newSwitch(): TerminalSwitch<String> {
        val switch = TerminalSwitch<String>(this + TestFrameClock(this))
        switch.spatial = tween(200)
        switch.fastEffects = tween(100)
        switch.effects = tween(150)
        return switch
    }

    @Test
    fun `the old frame stays up until the new pane paints, then both settle`() = runTest {
        val switch = newSwitch()
        switch.begin(frame = "old", direction = 1)
        assertSame("old", switch.outgoing)
        assertTrue(switch.holding)
        // The arriving pane is hidden on the far side until it has painted.
        assertEquals(0f, switch.incomingAlpha, 0f)
        assertEquals(1f, switch.incomingShift, 0f)

        advanceTimeBy(300)
        runCurrent()
        // While attaching, the old frame has left toward the exit side but is
        // still visible: no empty beat before the new pane.
        assertTrue(switch.holding)
        assertEquals(-1f, switch.outgoingShift, 0.001f)
        assertEquals(0.4f, switch.outgoingAlpha, 0.001f)

        switch.onIncomingPainted()
        assertFalse(switch.holding)
        advanceUntilIdle()
        assertNull(switch.outgoing)
        assertEquals(1f, switch.incomingAlpha, 0f)
        assertEquals(0f, switch.incomingShift, 0f)
    }

    @Test
    fun `a slow attach stops holding after the timeout`() = runTest {
        val switch = newSwitch()
        switch.begin(frame = "old", direction = -1)
        advanceTimeBy(700)
        runCurrent()
        assertFalse(switch.holding)
        advanceUntilIdle()
        assertNull(switch.outgoing)
        assertEquals(1f, switch.incomingAlpha, 0f)
    }

    @Test
    fun `a second switch before the first pane painted keeps the frame on screen`() = runTest {
        val switch = newSwitch()
        switch.begin(frame = "first", direction = 1)
        advanceTimeBy(50)
        // The pane we passed through never painted, so it has no frame.
        switch.begin(frame = null, direction = 1)
        assertSame("first", switch.outgoing)
        assertTrue(switch.holding)
        switch.onIncomingPainted()
        advanceUntilIdle()
        assertNull(switch.outgoing)
    }

    @Test
    fun `painting outside a switch changes nothing`() = runTest {
        val switch = newSwitch()
        switch.onIncomingPainted()
        assertFalse(switch.holding)
        assertEquals(1f, switch.incomingAlpha, 0f)
        assertNull(switch.outgoing)
    }

    @Test
    fun `cancel drops a switch in flight`() = runTest {
        val switch = newSwitch()
        switch.begin(frame = "old", direction = 1)
        switch.cancel()
        assertNull(switch.outgoing)
        assertFalse(switch.holding)
        assertEquals(1f, switch.incomingAlpha, 0f)
        advanceUntilIdle()
        assertNull(switch.outgoing)
    }

    @Test
    fun `a switch right after a reveal does not pin an invisible frame`() = runTest {
        val switch = newSwitch()
        switch.begin(frame = "a", direction = 1)
        switch.onIncomingPainted()
        // Second switch before the first reveal advanced a single frame: the
        // arriving pane is still fully transparent, so its frame starts at 0.
        switch.begin(frame = "b", direction = 1)
        switch.onIncomingPainted()
        advanceUntilIdle()
        assertNull(switch.outgoing)
    }

    @Test
    fun `release ends the hold for a failed attach`() = runTest {
        val switch = newSwitch()
        switch.begin(frame = "old", direction = 1)
        switch.release()
        assertFalse(switch.holding)
        advanceUntilIdle()
        assertNull(switch.outgoing)
    }
}
