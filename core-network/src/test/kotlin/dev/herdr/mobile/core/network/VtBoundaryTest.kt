package dev.herdr.mobile.core.network

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class VtBoundaryTest {
    @Test
    fun aFillWaitsOutSequencesAndCharactersSplitAcrossFrames() {
        val boundary = VtBoundary()
        boundary.feed("plain \u001b[38;5".toByteArray())
        assertFalse("inside a CSI", boundary.atGround)
        boundary.feed(";2m é".toByteArray().copyOfRange(0, 5))
        assertFalse("inside a UTF-8 character", boundary.atGround)
        boundary.feed(byteArrayOf(0xa9.toByte()))
        assertTrue(boundary.atGround)
        boundary.feed("\u001b]7;file://h/tmp".toByteArray())
        assertFalse("inside an OSC", boundary.atGround)
        boundary.feed("\u0007".toByteArray())
        assertTrue(boundary.atGround)
    }

    @Test
    fun kittyCommandsMarkTheirImageIds() {
        val boundary = VtBoundary()
        boundary.feed("\u001b_Ga=T,f=100,i=42,q=2;AAAA".toByteArray())
        assertFalse(boundary.atGround)
        boundary.feed("\u001b\\\u001b_Ga=d,d=I,i=7\u001b\\".toByteArray())
        assertTrue(boundary.atGround)
        assertEquals(setOf(42, 7), boundary.touched)
        boundary.reset()
        assertEquals(emptySet<Int>(), boundary.touched)
    }
}
