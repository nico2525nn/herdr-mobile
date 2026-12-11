package dev.herdr.mobile.core.network

import org.junit.Assert.assertEquals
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
    fun herdrRecordsAndMalformedSizesAreNotRex() {
        assertNull(parseRexRecord("""{"type":"ready","paneId":"w1:p1","cols":80,"rows":24}"""))
        assertNull(parseRexRecord("""{"type":"closed","reason":"finished"}"""))
        assertNull(parseRexRecord("""{"type":"snapshot","bytes":0}"""))
        assertNull(parseRexRecord("""{"type":"size","cols":0,"rows":24}"""))
        assertNull(parseRexRecord("""{"type":"size","cols":"x","rows":24}"""))
        assertNull(parseRexRecord("not json"))
    }
}
