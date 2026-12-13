package dev.herdr.mobile.core.network

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Assert.assertNull
import org.junit.Test

class RexRecordTest {
    @Test
    fun parsesSnapshotHeaderAndSize() {
        assertEquals(
            RexRecord.SnapshotHeader(bytes = 6101, historyRows = 512),
            parseRexRecord("""{"type":"snapshot","bytes":6101,"historyRows":512,"requestedRows":500}"""),
        )
        assertEquals(
            RexRecord.Size(cols = 80, rows = 24, owner = true),
            parseRexRecord("""{"type":"size","cols":80,"rows":24,"owner":true}"""),
        )
        assertEquals(
            RexRecord.Size(cols = 120, rows = 40, owner = false),
            parseRexRecord("""{"type":"size","cols":120,"rows":40,"owner":false}"""),
        )
    }

    @Test
    fun onlyAReadyThatSaysSoEnablesPings() {
        assertTrue(isPingReady("""{"type":"ready","paneId":"w1:p1","cols":0,"ping":true}"""))
        assertFalse(isPingReady("""{"type":"ready","paneId":"w1:p1","cols":0}"""))
        assertFalse(isPingReady("""{"type":"pong","ping":true}"""))
    }

    @Test
    fun onlyAZstdReadyTurnsDecodingOn() {
        assertTrue(isZstdReady("""{"type":"ready","paneId":"b","cols":0,"compression":"zstd"}"""))
        assertFalse(isZstdReady("""{"type":"ready","paneId":"b","cols":0}"""))
        assertFalse(isZstdReady("""{"type":"ready","compression":"zlib"}"""))
        assertFalse(isZstdReady("""{"type":"size","compression":"zstd"}"""))
    }

    @Test
    fun sideImageRecords() {
        val image = RexImage(id = 7, hash = "00ff00ff00ff00ff00ff00ff00ff00ff", width = 800, height = 450)
        assertEquals(
            RexRecord.Images(listOf(image)),
            parseRexRecord("""{"type":"images","items":[{"id":7,"hash":"${image.hash}","width":800,"height":450},{"id":8}]}"""),
        )
        assertEquals(
            RexRecord.ImageHeader(image),
            parseRexRecord("""{"type":"image","id":7,"hash":"${image.hash}","width":800,"height":450,"bytes":14284}"""),
        )
    }

    @Test
    fun herdrRecordsAndMalformedSizesAreNotRex() {
        assertNull(parseRexRecord("""{"type":"ready","paneId":"w1:p1","cols":80,"rows":24}"""))
        assertNull(parseRexRecord("""{"type":"closed","reason":"finished"}"""))
        assertNull(parseRexRecord("""{"type":"snapshot","bytes":0}"""))
        assertNull(parseRexRecord("""{"type":"size","cols":0,"rows":24}"""))
        assertNull(parseRexRecord("""{"type":"size","cols":"x","rows":24}"""))
        assertNull(parseRexRecord("not json"))
    }
}
