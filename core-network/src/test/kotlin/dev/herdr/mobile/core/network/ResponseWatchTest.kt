package dev.herdr.mobile.core.network

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ResponseWatchTest {
    @Test
    fun aWaitStartsOnTheFirstSendAndEndsOnAnyArrival() {
        var time = 1_000L
        val watch = ResponseWatch { time }
        val id = watch.sent()!!
        time += 50
        assertNull("typing more joins the open wait", watch.sent())
        assertEquals(1_000L, watch.openSince(id))
        assertTrue(watch.received())
        assertNull(watch.openSince(id))
        assertFalse("nothing to end", watch.received())
        val next = watch.sent()!!
        assertNull("an old wait's timer never reports the new one", watch.openSince(id))
        assertEquals(1_050L, watch.openSince(next))
    }
}
