package dev.herdr.mobile.feature.terminal

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class RexHistoryLadderTest {
    @Test
    fun climbsOneRungPerSnapshotAndNeverDoubleRequests() {
        val ladder = RexHistoryLadder(initial = 2_000)
        assertNull("the first snapshot is still on its way", ladder.next())
        ladder.received(2_000)
        assertEquals(8_000, ladder.next())
        assertNull("one request at a time", ladder.next())
        ladder.received(8_000)
        assertEquals(32_000, ladder.next())
        ladder.received(32_000)
        assertEquals(1_000_000, ladder.next())
    }

    @Test
    fun fewerRowsThanAskedMeansTheWholeHistoryArrived() {
        val ladder = RexHistoryLadder(initial = 2_000)
        ladder.received(113)
        assertTrue(ladder.exhausted)
        assertNull(ladder.next())
    }

    @Test
    fun aShortUpgradeStopsTheLadder() {
        val ladder = RexHistoryLadder(initial = 2_000)
        ladder.received(2_000)
        assertEquals(8_000, ladder.next())
        ladder.received(5_400)
        assertTrue(ladder.exhausted)
        assertNull(ladder.next())
    }
}
