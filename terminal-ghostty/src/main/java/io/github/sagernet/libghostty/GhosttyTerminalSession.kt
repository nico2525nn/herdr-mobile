package io.github.sagernet.libghostty

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.net.Uri
import android.os.Handler
import android.os.Looper
import android.util.Log
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.concurrent.atomic.AtomicBoolean
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

/**
 * Threading: [feedOutput] and [finish] may be called from any thread. All other methods and
 * property writes must happen on the main thread. State flows and [EventListener] methods are
 * updated on the main thread, except [exitStatus], which is updated on the thread that calls
 * [finish]. [Transport] methods may be called from any thread that calls [feedOutput], and from
 * the main thread; implementations must be thread safe and must not block.
 *
 * Lifecycle: [close] is idempotent; after it, every method is a no-op.
 */
public class GhosttyTerminalSession private constructor(
    context: Context,
    private val options: Options,
    snapshot: ByteArray?,
) {

    public constructor(context: Context, options: Options = Options()) : this(context, options, null)

    public class Options(
        public val columns: Int = 80,
        public val rows: Int = 24,
        public val maxScrollbackLines: Long = 10_000,
        public val reportedVersion: String = "libghostty-android",
        public val terminfoName: String? = "xterm-256color",
        public val defaultCursorStyle: GhosttyCursorStyle = GhosttyCursorStyle.BLOCK,
        public val defaultCursorBlink: Boolean = true,
    ) {
        init {
            require(columns >= 1) { "columns must be >= 1" }
            require(rows >= 1) { "rows must be >= 1" }
            require(maxScrollbackLines >= 0) { "maxScrollbackLines must be >= 0" }
        }
    }

    public interface EventListener {
        public fun onBell(session: GhosttyTerminalSession) {}

        public fun onNotification(session: GhosttyTerminalSession, title: String, body: String) {}
    }

    public interface Transport {
        public fun sendInput(data: ByteArray)

        public fun sendResize(columns: Int, rows: Int, widthPixels: Int, heightPixels: Int)

        public fun close()
    }

    private val context = context.applicationContext

    private val mainHandler = Handler(Looper.getMainLooper())

    internal val terminalAccess = Any()

    internal var handle = if (snapshot == null) {
        GhosttyVt.nativeCreate(
            options.columns,
            options.rows,
            options.maxScrollbackLines,
            options.reportedVersion,
            options.terminfoName,
            options.defaultCursorStyle.nativeValue,
            options.defaultCursorBlink,
            this,
        )
    } else {
        GhosttyVt.nativeSnapshotDecode(snapshot, options.reportedVersion, options.terminfoName, this)
    }
        private set

    internal inline fun <T> withTerminal(block: (Long) -> T): T? = synchronized(terminalAccess) {
        if (handle == 0L) null else block(handle)
    }

    internal val terminalAlive: Boolean
        get() = synchronized(terminalAccess) { handle != 0L }

    public var eventListener: EventListener? = null

    public var systemClipboardWriteEnabled: Boolean = true

    public var transport: Transport? = null
        set(value) {
            field = value
            if (value != null && requestedColumns > 0 && requestedRows > 0) {
                sentColumns = 0
                sentRows = 0
                sentCellWidthPixels = 0
                sentCellHeightPixels = 0
                sendTransportResize()
            }
        }

    private val _title = MutableStateFlow<String?>(null)
    public val title: StateFlow<String?> = _title.asStateFlow()

    private val _workingDirectory = MutableStateFlow<String?>(null)
    public val workingDirectory: StateFlow<String?> = _workingDirectory.asStateFlow()

    private val _progress = MutableStateFlow<GhosttyProgress?>(null)
    public val progress: StateFlow<GhosttyProgress?> = _progress.asStateFlow()

    private val _backgroundColor = MutableStateFlow<Int?>(null)
    public val backgroundColor: StateFlow<Int?> = _backgroundColor.asStateFlow()

    private val _exitStatus = MutableStateFlow<Int?>(null)
    public val exitStatus: StateFlow<Int?> = _exitStatus.asStateFlow()

    public val isFinished: Boolean
        get() = _exitStatus.value != null

    public var selectionBackground: Int? = null

    public var selectionForeground: Int? = null

    public var columns: Int = 0
        private set

    public var rows: Int = 0
        private set

    public val hasAttachedView: Boolean
        get() = attachedView != null

    @Volatile
    private var clipboardReadApproved = false
    private val clipboardReadPromptPending = AtomicBoolean(false)
    private var attachedView: GhosttyTerminalView? = null
    private var cellWidthPixels = 0
    private var cellHeightPixels = 0

    /** The grid the view asks the remote side for (sent on the transport). */
    private var requestedColumns = 0
    private var requestedRows = 0

    /**
     * The grid the remote terminal really has, when the remote decides it
     * (Rex: the block owner's size). The engine follows it; the view's own
     * size is still sent as a request. Null: the engine follows the view.
     */
    private var remoteGrid: IntArray? = null

    // Re-applied when a snapshot replaces the terminal.
    private var lastTheme: GhosttyTheme? = null
    private var lastDark: Boolean? = null
    private var lastCursorStyle: GhosttyCursorStyle? = null

    private var sentColumns = 0
    @Volatile
    private var framePostPending = false
    private var sentRows = 0
    private var sentCellWidthPixels = 0
    private var sentCellHeightPixels = 0
    private var resizeSendScheduled = false
    private val resizeSendRunnable = Runnable {
        resizeSendScheduled = false
        sendTransportResize()
    }

    init {
        withTerminal { drainEvents(it) }
    }

    internal fun attach(view: GhosttyTerminalView) {
        check(attachedView == null || attachedView === view) {
            "session is already attached to another view"
        }
        attachedView = view
    }

    internal fun detach(view: GhosttyTerminalView) {
        if (attachedView === view) {
            attachedView = null
        }
    }

    public fun feedOutput(data: ByteArray, offset: Int = 0, length: Int = data.size) {
        val response = withTerminal { GhosttyVt.nativeWrite(it, data, offset, length) }
        if (response != null && response.isNotEmpty()) {
            // timg abandons its kitty graphics probe when the DA1 reply does not
            // arrive within a small time budget.
            sendRawInput(response)
        }
        // One post per frame: high-throughput output used to enqueue a
        // Runnable per socket chunk.
        if (!framePostPending) {
            framePostPending = true
            mainHandler.post {
                framePostPending = false
                withTerminal { drainEvents(it) }
                attachedView?.scheduleFrame()
            }
        }
    }

    private fun drainEvents(handle: Long) {
        val flags = GhosttyVt.nativeTakeEventFlags(handle)
        if (flags == 0) return
        if (flags and GhosttyVt.EVENT_TITLE != 0) {
            _title.value = GhosttyVt.nativeGetTitle(handle)?.toString(Charsets.UTF_8)
        }
        if (flags and GhosttyVt.EVENT_BELL != 0) {
            attachedView?.onSessionBell()
            eventListener?.onBell(this)
        }
        if (flags and GhosttyVt.EVENT_CLIPBOARD != 0) {
            val text = GhosttyVt.nativeTakeClipboard(handle)?.toString(Charsets.UTF_8)
            if (systemClipboardWriteEnabled && !text.isNullOrEmpty()) {
                (context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager)
                    .setPrimaryClip(ClipData.newPlainText(null, text))
            }
        }
        if (flags and GhosttyVt.EVENT_PWD != 0) {
            _workingDirectory.value = GhosttyVt.nativeGetPwd(handle)
                ?.toString(Charsets.UTF_8)
                ?.let(::pwdToPath)
        }
        if (flags and GhosttyVt.EVENT_NOTIFICATION != 0) {
            while (true) {
                val packed = GhosttyVt.nativeTakeNotification(handle) ?: break
                val titleLength = ByteBuffer.wrap(packed).order(ByteOrder.LITTLE_ENDIAN).int
                eventListener?.onNotification(
                    this,
                    String(packed, 4, titleLength, Charsets.UTF_8),
                    String(packed, 4 + titleLength, packed.size - 4 - titleLength, Charsets.UTF_8),
                )
            }
        }
        if (flags and GhosttyVt.EVENT_PROGRESS != 0) {
            val progress = GhosttyVt.nativeGetProgress(handle)
            if (progress != null) {
                _progress.value = when (progress[0]) {
                    GhosttyVt.PROGRESS_STATE_SET -> GhosttyProgressState.SET
                    GhosttyVt.PROGRESS_STATE_ERROR -> GhosttyProgressState.ERROR
                    GhosttyVt.PROGRESS_STATE_INDETERMINATE -> GhosttyProgressState.INDETERMINATE
                    GhosttyVt.PROGRESS_STATE_PAUSE -> GhosttyProgressState.PAUSE
                    else -> null
                }?.let { GhosttyProgress(it, progress[1].takeIf { percent -> percent >= 0 }) }
            }
        }
        if (flags and GhosttyVt.EVENT_COLORS != 0) {
            _backgroundColor.value = GhosttyVt.nativeGetBackgroundColor(handle).takeIf { it != 0 }
        }
    }

    private fun pwdToPath(raw: String): String? {
        if (raw.isEmpty()) return null
        if (!raw.startsWith("file://")) return raw
        return Uri.parse(raw).path?.takeIf { it.isNotEmpty() }
    }

    public fun setColorScheme(dark: Boolean) {
        lastDark = dark
        val report = withTerminal { GhosttyVt.nativeSetColorScheme(it, dark) }
        if (report != null && report.isNotEmpty()) sendRawInput(report)
    }

    private val clipboardManager: ClipboardManager
        get() = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager

    internal fun readClipboardText(): String? = clipboardManager
        .primaryClip
        ?.takeIf { it.itemCount > 0 }
        ?.getItemAt(0)
        ?.coerceToText(context)
        ?.toString()

    // Called from native on the thread that calls [feedOutput].
    @Suppress("unused")
    private fun clipboardHasText(): Boolean = try {
        clipboardManager.hasPrimaryClip()
    } catch (e: Exception) {
        Log.e(TAG, "clipboard query failed", e)
        false
    }

    // Called from native on the thread that calls [feedOutput].
    @Suppress("unused")
    private fun readClipboardForProgram(granted: Boolean): ByteArray? {
        if (!granted && !clipboardReadApproved) {
            if (clipboardReadPromptPending.compareAndSet(false, true)) {
                mainHandler.post {
                    val view = attachedView
                    if (view == null) {
                        clipboardReadPromptPending.set(false)
                        return@post
                    }
                    view.uiHandler.requestClipboardRead(view.context) { approved ->
                        clipboardReadPromptPending.set(false)
                        if (approved) clipboardReadApproved = true
                    }
                }
            }
            return null
        }
        return try {
            readClipboardText().orEmpty().toByteArray(Charsets.UTF_8)
        } catch (e: Exception) {
            Log.e(TAG, "clipboard read failed", e)
            null
        }
    }

    /** Alt-screen / mouse-tracking flags of the current viewport (diagnostics). */
    public fun viewportState(): Int = withTerminal { GhosttyVt.nativeViewportState(it) } ?: 0

    /** Viewport scrollbar as [total, offset, length] rows, or null without scrollback. */
    public fun scrollbar(): LongArray? = withTerminal { GhosttyVt.nativeScrollbar(it) }

    /** Return the viewport to the live screen. */
    public fun scrollToBottom() {
        withTerminal { GhosttyVt.nativeScrollToBottom(it) }
        attachedView?.scheduleFrame()
    }

    /** Set the default cursor style (applied until the program changes it). */
    public fun setDefaultCursorStyle(style: GhosttyCursorStyle) {
        lastCursorStyle = style
        withTerminal { GhosttyVt.nativeSetDefaultCursorStyle(it, style.nativeValue) }
        attachedView?.scheduleFrame()
    }

    public fun sendFocus(gained: Boolean) {
        if (isFinished) return
        val report = withTerminal { GhosttyVt.nativeEncodeFocus(it, gained) }
        if (report != null && report.isNotEmpty()) sendRawInput(report)
    }

    public fun sendTypedInput(data: ByteArray) {
        sendRawInput(sanitizeInput(data))
    }

    public fun sendRawInput(data: ByteArray) {
        val currentTransport = transport ?: return
        try {
            currentTransport.sendInput(data)
        } catch (e: Exception) {
            Log.e(TAG, "transport send input failed", e)
            if (!isFinished) finish(-1)
        }
    }

    public fun screenText(): String? = withTerminal { GhosttyVt.nativeViewportText(it) }
        ?.toString(Charsets.UTF_8)

    public fun selectionText(): String? = withTerminal { GhosttyVt.nativeSelectionText(it) }
        ?.toString(Charsets.UTF_8)

    public fun transcriptText(): String? = withTerminal { GhosttyVt.nativeTranscriptText(it) }
        ?.toString(Charsets.UTF_8)

    /**
     * Returns null while the terminal is inside an unfinished escape sequence longer than 8 MiB.
     * The snapshot format is not yet stable across library versions.
     */
    public fun saveSnapshot(): ByteArray? = withTerminal { GhosttyVt.nativeSnapshotEncode(it) }

    public fun resize(columns: Int, rows: Int, cellWidthPixels: Int, cellHeightPixels: Int) {
        requestedColumns = columns
        requestedRows = rows
        val grid = remoteGrid
        if (grid != null) {
            resizeTerminal(grid[0], grid[1], cellWidthPixels, cellHeightPixels)
        } else {
            resizeTerminal(columns, rows, cellWidthPixels, cellHeightPixels)
        }
        scheduleTransportResize()
    }

    /**
     * The remote terminal's real grid (Rex `size`). The engine takes it at
     * once, so the bytes that follow land on the grid they were written for.
     */
    public fun applyRemoteGrid(columns: Int, rows: Int) {
        if (columns <= 0 || rows <= 0) return
        remoteGrid = intArrayOf(columns, rows)
        resizeTerminal(columns, rows, cellWidthPixels, cellHeightPixels)
        attachedView?.onRemoteGrid(columns, rows) ?: Unit
    }

    /**
     * Replaces the whole terminal state with a decoded Ghostty snapshot (Rex
     * attach, or a re-cut with more history). The transport, theme, cursor
     * style and the viewport's distance from the live bottom are kept.
     * Returns false and keeps the old state when the bytes do not decode.
     */
    public fun replaceWithSnapshot(snapshot: ByteArray): Boolean = installSnapshot(decodeSnapshot(snapshot))

    /**
     * Decodes a snapshot into a new terminal that nothing else sees yet; safe
     * off the main thread (a 1.7 MB snapshot with images took the UI thread
     * for whole frames on every pane switch). Returns 0 on failure. Hand the
     * result to [installSnapshot] or [freeDecodedSnapshot].
     */
    public fun decodeSnapshot(snapshot: ByteArray): Long =
        GhosttyVt.nativeSnapshotDecode(snapshot, options.reportedVersion, options.terminfoName, this)

    public fun freeDecodedSnapshot(decoded: Long) {
        if (decoded != 0L) GhosttyVt.nativeFree(decoded)
    }

    /** Main thread: swaps in a terminal from [decodeSnapshot]. */
    public fun installSnapshot(decoded: Long): Boolean {
        if (decoded == 0L) return false
        val before = withTerminal { GhosttyVt.nativeScrollbar(it) }
        val fromBottom = before?.let { (it[0] - it[1] - it[2]).coerceAtLeast(0) } ?: 0L
        val old = synchronized(terminalAccess) {
            val previous = handle
            handle = decoded
            previous
        }
        if (old != 0L) GhosttyVt.nativeFree(old)
        withTerminal { terminal ->
            lastTheme?.let { theme ->
                GhosttyVt.nativeSetTheme(
                    terminal,
                    theme.foreground?.toUInt()?.toLong() ?: -1L,
                    theme.background?.toUInt()?.toLong() ?: -1L,
                    theme.cursorColor?.toUInt()?.toLong() ?: -1L,
                    LongArray(theme.palette.size) { index -> theme.palette[index]?.toUInt()?.toLong() ?: -1L },
                )
            }
            // No report to the program: this is a local re-render.
            lastDark?.let { GhosttyVt.nativeSetColorScheme(terminal, it) }
            lastCursorStyle?.let { GhosttyVt.nativeSetDefaultCursorStyle(terminal, it.nativeValue) }
            if (fromBottom > 0) GhosttyVt.nativeScroll(terminal, -fromBottom.coerceAtMost(Int.MAX_VALUE.toLong()).toInt())
            drainEvents(terminal)
        }
        // The decoded grid is the remote one until a size record says more.
        this.columns = 0
        this.rows = 0
        remoteGrid?.let { grid -> resizeTerminal(grid[0], grid[1], cellWidthPixels, cellHeightPixels) }
        attachedView?.onTerminalReplaced()
        return true
    }

    // Resizing to a size the terminal is only going to hold for the length of a
    // keyboard animation must not reach the transport: a remote shell redrawing
    // for a size that is already gone leaves its prompt mid-line.
    internal fun resizeTerminal(columns: Int, rows: Int, cellWidthPixels: Int, cellHeightPixels: Int) {
        if (columns == this.columns && rows == this.rows &&
            cellWidthPixels == this.cellWidthPixels && cellHeightPixels == this.cellHeightPixels
        ) {
            return
        }
        this.columns = columns
        this.rows = rows
        this.cellWidthPixels = cellWidthPixels
        this.cellHeightPixels = cellHeightPixels
        withTerminal { GhosttyVt.nativeResize(it, columns, rows, cellWidthPixels, cellHeightPixels) }
    }

    private fun scheduleTransportResize() {
        if (transport == null) return
        // zsh erases its end-of-line mark by printing COLUMNS-1 spaces and a
        // carriage return, so a prompt printed before the shell learns the
        // real width leaves the mark on screen.
        if (requestedColumns != sentColumns) {
            if (resizeSendScheduled) {
                resizeSendScheduled = false
                mainHandler.removeCallbacks(resizeSendRunnable)
            }
            sendTransportResize()
            return
        }
        if (resizeSendScheduled) mainHandler.removeCallbacks(resizeSendRunnable)
        resizeSendScheduled = true
        mainHandler.postDelayed(resizeSendRunnable, RESIZE_SEND_DEBOUNCE_MS)
    }

    private fun sendTransportResize() {
        val currentTransport = transport ?: return
        if (requestedColumns == sentColumns && requestedRows == sentRows &&
            cellWidthPixels == sentCellWidthPixels && cellHeightPixels == sentCellHeightPixels
        ) {
            return
        }
        sentColumns = requestedColumns
        sentRows = requestedRows
        sentCellWidthPixels = cellWidthPixels
        sentCellHeightPixels = cellHeightPixels
        try {
            currentTransport.sendResize(
                requestedColumns,
                requestedRows,
                requestedColumns * cellWidthPixels,
                requestedRows * cellHeightPixels,
            )
        } catch (e: Exception) {
            Log.e(TAG, "transport send resize failed", e)
            if (!isFinished) finish(-1)
        }
    }

    public fun setTheme(theme: GhosttyTheme) {
        lastTheme = theme
        selectionBackground = theme.selectionBackground
        selectionForeground = theme.selectionForeground
        withTerminal {
            GhosttyVt.nativeSetTheme(
                it,
                theme.foreground?.toUInt()?.toLong() ?: -1L,
                theme.background?.toUInt()?.toLong() ?: -1L,
                theme.cursorColor?.toUInt()?.toLong() ?: -1L,
                LongArray(theme.palette.size) { index ->
                    theme.palette[index]?.toUInt()?.toLong() ?: -1L
                },
            )
            _backgroundColor.value = GhosttyVt.nativeGetBackgroundColor(it).takeIf { color -> color != 0 }
        }
        attachedView?.scheduleFrame()
    }

    public fun finish(exitCode: Int = 0) {
        _exitStatus.value = exitCode
    }

    public fun close() {
        try {
            transport?.close()
        } catch (e: Exception) {
            Log.e(TAG, "transport close failed", e)
        }
        transport = null
        mainHandler.post {
            withTerminal {
                GhosttyVt.nativeFree(it)
                handle = 0
            }
        }
    }

    private fun sanitizeInput(data: ByteArray): ByteArray {
        var i = 0
        while (i < data.size) {
            val byte = data[i].toInt()
            if (byte == 0x0A || (byte == 0x1B && isBracketedPasteMarker(data, i))) break
            i++
        }
        if (i == data.size) return data
        val result = ByteArray(data.size)
        data.copyInto(result, endIndex = i)
        var writePosition = i
        while (i < data.size) {
            val byte = data[i]
            if (byte.toInt() == 0x1B && isBracketedPasteMarker(data, i)) {
                i += 6
                continue
            }
            result[writePosition++] = if (byte.toInt() == 0x0A) 0x0D else byte
            i++
        }
        return if (writePosition == result.size) result else result.copyOf(writePosition)
    }

    private fun isBracketedPasteMarker(data: ByteArray, i: Int): Boolean = i + 5 < data.size &&
        data[i + 1] == '['.code.toByte() &&
        data[i + 2] == '2'.code.toByte() &&
        data[i + 3] == '0'.code.toByte() &&
        (data[i + 4] == '0'.code.toByte() || data[i + 4] == '1'.code.toByte()) &&
        data[i + 5] == '~'.code.toByte()

    public companion object {
        /**
         * Returns null when [snapshot] is not a complete snapshot. Only [Options.reportedVersion] and
         * [Options.terminfoName] apply; every other option is restored from the snapshot.
         */
        public fun restore(
            context: Context,
            snapshot: ByteArray,
            options: Options = Options(),
        ): GhosttyTerminalSession? =
            GhosttyTerminalSession(context, options, snapshot).takeIf { it.terminalAlive }

        private const val TAG = "GhosttyTerminalSession"
        private const val RESIZE_SEND_DEBOUNCE_MS = 100L
    }
}
