package dev.herdr.mobile.feature.terminal

import dev.herdr.mobile.core.designsystem.LinkTone
import dev.herdr.mobile.core.designsystem.UiMessage
import dev.herdr.mobile.core.model.ConnectionState
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class TerminalLinkStatusTest {

    private fun status(
        connection: ConnectionState,
        stale: Boolean = false,
        failure: UiMessage? = null,
        detached: String? = null,
        elapsed: Long = 0,
        hasBackend: Boolean = true,
        stalled: Boolean = false,
    ) = terminalLinkStatus(connection, stale, failure, detached, elapsed, hasBackend, stalled)

    @Test
    fun `no backend is the placeholder's state, not a row`() {
        assertNull(status(ConnectionState.RECONNECTING, hasBackend = false))
    }

    @Test
    fun `a healthy attached terminal has no row`() {
        assertNull(status(ConnectionState.CONNECTED))
    }

    @Test
    fun `a live link with an attach failure leaves the failure block alone`() {
        assertNull(
            status(
                ConnectionState.CONNECTED,
                failure = UiMessage.AttachFailed("pane_not_found"),
            ),
        )
    }

    @Test
    fun `reconnecting counts in tenths, then seconds, then minutes`() {
        assertEquals(TerminalLinkStatus("Reconnecting", LinkTone.BUSY), status(ConnectionState.RECONNECTING, elapsed = 300))
        assertEquals(TerminalLinkStatus("Reconnecting", LinkTone.BUSY, "7.4s"), status(ConnectionState.RECONNECTING, elapsed = 7_480))
        assertEquals(TerminalLinkStatus("Reconnecting", LinkTone.BUSY, "42s"), status(ConnectionState.RECONNECTING, elapsed = 42_900))
        assertEquals(TerminalLinkStatus("Reconnecting", LinkTone.BUSY, "2m 05s"), status(ConnectionState.RECONNECTING, elapsed = 125_000))
    }

    @Test
    fun `an unanswered pane on a live link says no response`() {
        assertEquals(
            TerminalLinkStatus("No response", LinkTone.BUSY, "0.6s"),
            status(ConnectionState.CONNECTED, stalled = true, elapsed = 640),
        )
    }

    @Test
    fun `a failed link is a red row`() {
        assertEquals(
            TerminalLinkStatus("Link down", LinkTone.ERROR),
            status(ConnectionState.FAILED),
        )
    }

    @Test
    fun `a detached stream on a live link says reattaching`() {
        assertEquals(
            TerminalLinkStatus("Reattaching", LinkTone.BUSY),
            status(ConnectionState.CONNECTED, detached = "released"),
        )
    }

    @Test
    fun `lagged resync and stale have distinct copy`() {
        assertEquals(
            TerminalLinkStatus("Resyncing", LinkTone.BUSY),
            status(ConnectionState.CONNECTED, detached = "lagged_resync"),
        )
        assertEquals(
            TerminalLinkStatus("Refreshing", LinkTone.WARNING),
            status(ConnectionState.CONNECTED, stale = true),
        )
    }
}
