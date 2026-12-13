package dev.herdr.mobile.feature.terminal

import dev.herdr.mobile.core.model.TerminalAttachmentState
import dev.herdr.mobile.core.network.TerminalConnection
import dev.herdr.mobile.core.network.TerminalInbound
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.filterIsInstance
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.mapNotNull
import kotlinx.coroutines.flow.stateIn

/**
 * One live pane stream, with the attachment lifecycle the screen gates on.
 *
 * The screen never sees network types; this adapter is the only place that
 * knows both sides.
 */
class ConnectionTerminalBackend(
    connection: TerminalConnection,
    scope: CoroutineScope,
) {

    private val inner: TerminalConnection = connection

    /** Rex panes: snapshots, a remote grid, local scrolling. */
    val isRex: Boolean get() = inner.backendMode == dev.herdr.mobile.core.model.BackendMode.REX

    val state: StateFlow<BackendState> = connection.state
        .map { s ->
            when (s) {
                is TerminalAttachmentState.Idle -> BackendState.Idle
                is TerminalAttachmentState.Attaching -> BackendState.Attaching(s.paneId)
                is TerminalAttachmentState.Attached ->
                    BackendState.Attached(
                        s.paneId, s.cols, s.rows,
                        s.historyRows, s.historyTruncated, s.historyError,
                        s.visibleOk,
                    )

                is TerminalAttachmentState.Detached -> BackendState.Detached(s.reason)
                is TerminalAttachmentState.Failed -> BackendState.Failed(s.code, s.message)
            }
        }
        .stateIn(scope, SharingStarted.WhileSubscribed(5_000), BackendState.Idle)

    val bytes: Flow<ByteArray> =
        inner.inbound.filterIsInstance<TerminalInbound.Bytes>().map { it.data }

    /**
     * Everything the engine consumes, in stream order: output bytes, and on
     * Rex panes the snapshots that replace the terminal and the real grid.
     */
    val frames: Flow<EngineFrame> = inner.inbound.mapNotNull { inbound ->
        when (inbound) {
            is TerminalInbound.Bytes -> EngineFrame.Output(inbound.data)
            is TerminalInbound.Snapshot -> EngineFrame.Snapshot(inbound.data, inbound.historyRows)
            is TerminalInbound.RemoteSize -> EngineFrame.Grid(inbound.cols, inbound.rows, inbound.owner)
            else -> null
        }
    }

    /** When the pane stopped answering input, or null (see TerminalConnection.stalledSince). */
    val stalledSince: StateFlow<Long?> get() = inner.stalledSince

    suspend fun requestHistory(rows: Int) = inner.requestHistory(rows)

    fun clearReplayCache() = inner.clearReplayCache()

    suspend fun send(data: ByteArray) = inner.send(data)

    suspend fun sendText(text: String) = inner.sendText(text)

    suspend fun resize(cols: Int, rows: Int) = inner.resize(cols, rows)

    suspend fun scrollRemote(lines: Int, allowPageKey: Boolean, unit: String) =
        inner.scrollRemote(lines, allowPageKey = allowPageKey, unit = unit)

    suspend fun scrollHostTo(offsetFromBottom: Long) =
        inner.scrollHostTo(offsetFromBottom)
    suspend fun release() = inner.release()
}

/** What the terminal engine consumes from a backend, in stream order. */
sealed interface EngineFrame {
    class Output(val data: ByteArray) : EngineFrame
    class Snapshot(val data: ByteArray, val historyRows: Int) : EngineFrame
    data class Grid(val cols: Int, val rows: Int, val owner: Boolean) : EngineFrame
}
