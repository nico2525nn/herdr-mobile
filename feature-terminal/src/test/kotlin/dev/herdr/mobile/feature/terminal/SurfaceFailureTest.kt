package dev.herdr.mobile.feature.terminal

import dev.herdr.mobile.core.designsystem.UiMessage
import dev.herdr.mobile.core.model.ConnectionState
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class SurfaceFailureTest {
    private val failed = BackendState.Failed(code = "attach_failed", message = "busy")

    @Test
    fun `a failure replaces the terminal only while the link is up`() {
        assertEquals("Attach failed (attach_failed): busy", surfaceFailure(ConnectionState.CONNECTED, failed, null)?.message)
        assertNull(surfaceFailure(ConnectionState.RECONNECTING, failed, null))
        assertNull(surfaceFailure(ConnectionState.RECONNECTING, BackendState.Idle, UiMessage.ReconnectTimedOut))
        assertEquals("Reconnect timed out", surfaceFailure(ConnectionState.CONNECTED, BackendState.Idle, UiMessage.ReconnectTimedOut)?.title)
    }
}
