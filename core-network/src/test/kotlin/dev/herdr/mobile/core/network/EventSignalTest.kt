package dev.herdr.mobile.core.network

import dev.herdr.mobile.core.model.SemanticEvent
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class EventSignalTest {
    @Test
    fun anEventThatDoesNotDecodeStillTakesItsSeqAsASnapshotRequest() {
        val signal = eventSignal("""{"type":"pane.status_changed","seq":7,"status":{"not":"a status"}}""")
        assertEquals(EventSocket.Signal.Event(SemanticEvent(seq = 7, type = SemanticEvent.TYPE_SNAPSHOT_REQUIRED)), signal)
    }

    @Test
    fun framesWithoutASeqAreIgnored() {
        assertNull(eventSignal("not json"))
        assertNull(eventSignal("""{"type":"pane.status_changed"}"""))
        assertEquals(EventSocket.Signal.Ready(3), eventSignal("""{"type":"stream.ready","seq":3}"""))
    }
}
