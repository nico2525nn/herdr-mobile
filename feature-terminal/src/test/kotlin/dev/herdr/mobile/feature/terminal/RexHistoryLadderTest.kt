package dev.herdr.mobile.feature.terminal

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class RexHistoryLadderTest {
    @Test
    fun climbsOneRungPerSnapshotAndNeverDoubleRequests() {
        val ladder = RexHistoryLadder(initial = 150)
        assertNull("the first snapshot is still on its way", ladder.next())
        ladder.received(150)
        assertEquals(1_000, ladder.next())
        ladder.received(1_000)
        assertEquals(4_000, ladder.next())
        assertNull("one request at a time", ladder.next())
        ladder.received(4_000)
        assertEquals(16_000, ladder.next())
        ladder.received(16_000)
        assertEquals(1_000_000, ladder.next())
    }

    @Test
    fun fewerRowsThanAskedMeansTheWholeHistoryArrived() {
        val ladder = RexHistoryLadder(initial = 1_000)
        ladder.received(113)
        assertTrue(ladder.exhausted)
        assertNull(ladder.next())
    }

    @Test
    fun aShortUpgradeStopsTheLadder() {
        val ladder = RexHistoryLadder(initial = 1_000)
        ladder.received(1_000)
        assertEquals(4_000, ladder.next())
        ladder.received(2_700)
        assertTrue(ladder.exhausted)
        assertNull(ladder.next())
    }
}
