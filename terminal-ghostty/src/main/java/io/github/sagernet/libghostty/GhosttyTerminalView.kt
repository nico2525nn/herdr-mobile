package io.github.sagernet.libghostty

import android.content.ActivityNotFoundException
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.Rect
import android.graphics.Typeface
import android.net.Uri
import android.os.Build
import android.os.SystemClock
import android.text.InputType
import android.util.AttributeSet
import android.util.DisplayMetrics
import android.util.Log
import android.util.TypedValue
import android.view.Choreographer
import android.view.GestureDetector
import android.view.HapticFeedbackConstants
import android.view.InputDevice
import android.view.KeyCharacterMap
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.ScaleGestureDetector
import android.view.View
import android.view.WindowInsets
import android.view.accessibility.AccessibilityManager
import android.view.accessibility.AccessibilityNodeInfo
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import android.view.inputmethod.InputMethodManager
import android.widget.OverScroller
import java.nio.ByteBuffer
import java.nio.ByteOrder
import kotlin.math.abs
import kotlin.math.ceil
import kotlin.math.max
import kotlin.math.roundToInt
import android.provider.Settings as AndroidSettings

public class GhosttyTerminalView @JvmOverloads constructor(
    context: Context,
    attrs: AttributeSet? = null,
) : View(context, attrs) {

    public interface Listener {
        public fun onFontSizeChanged(view: GhosttyTerminalView, fontSizeSp: Float) {}

        public fun onFinishedSessionKey(view: GhosttyTerminalView) {}
    }

    public var listener: Listener? = null

    public var extraKeysState: GhosttyExtraKeysState? = null

    public var uiHandler: GhosttyUiHandler = object : GhosttyUiHandler {}

    public var bellHapticEnabled: Boolean = true

    public var showImeOnTap: Boolean = false

    // Samsung keyboards keep their composing state across a TYPE_NULL field
    // (termux/termux-app#686); a char-based text class makes them reset it.
    public var enforceCharBasedInput: Boolean = false
        set(value) {
            if (field == value) return
            field = value
            (context.getSystemService(Context.INPUT_METHOD_SERVICE) as InputMethodManager).restartInput(this)
        }

    private var imeRequestedUntil = 0L

    /** Matches plain text as a URL, in addition to the hyperlinks the terminal reported. */
    public var urlDetectionEnabled: Boolean = false

    public var urlPattern: Regex = Regex("""https?://\S+""")

    /**
     * How vertical scroll gestures are interpreted.
     *
     * AUTO lets the engine decide from its own modes (mouse → wheel, alt screen
     * → keys, otherwise local scrollback). The app overrides this when the
     * daemon reports pane facts the local engine cannot know yet (attach
     * replays text, not the app's DECSET history).
     */
    public enum class ScrollRouting { AUTO, LOCAL, REMOTE_WHEEL, REMOTE_PAGE, REMOTE_HOST, REMOTE_SERVER }

    public var scrollRouting: ScrollRouting = ScrollRouting.AUTO
        set(value) {
            if (field != value) {
                field = value
                stopActiveScroll()
            }
        }

    /**
     * A route can change between finger release and the first fling frame
     * (pane facts arrive after attach). The range chosen at release then no
     * longer applies, and the remaining inertia would be forwarded through
     * the new route. Drop it together with any partial accumulator.
     */
    private fun stopActiveScroll() {
        scroller.forceFinished(true)
        flingLastY = 0
        scrollAccumulator = 0f
        pageAccumulator = 0
        wheelRowAccumulator = 0f
        mouseWheelAccumulator = 0
    }

    /** The engine owns a scrollbar only when the host does not own the viewport. */
    private val localScrollUi: Boolean
        get() = scrollRouting != ScrollRouting.REMOTE_HOST &&
            scrollRouting != ScrollRouting.REMOTE_SERVER

    /** Rows of finger travel per wheel notch for the pane's agent. */
    public var wheelRowsPerEvent: Float = 1f
        set(value) {
            if (field != value) {
                field = value
                wheelRowAccumulator = 0f
            }
        }

    /**
     * REMOTE_WHEEL may send raw SGR reports even when the engine has not seen
     * mouse mode yet (attach replays text). Only agent panes may: on a shell
     * those bytes would be echoed as literal text.
     */
    public var allowRawWheel: Boolean = false

    /**
     * The program in the pane owns its scrolling and its bounds (a Rex pane:
     * the engine's own modes decide, nothing scrolls a remote host). Its
     * flings are not cut to half a screen at quarter speed, and wheel rows a
     * fast drag produces beyond the per-event cap carry to the next event
     * instead of being dropped; together those made Codex feel slow.
     */
    public var programOwnsScroll: Boolean = false

    /** Names the program whose wheel stride this view learns; see [WheelStride]. */
    public var wheelStrideKey: String?
        get() = wheelStride.key
        set(value) {
            wheelStride.key = value
        }

    private val strideSettleRunnable: Runnable = Runnable { wheelStride.settle() }
    private val wheelStride: WheelStride = WheelStride(
        context,
        rowSignatures = { grid.rowSignatures() },
        restartSettleTimer = {
            removeCallbacks(strideSettleRunnable)
            postDelayed(strideSettleRunnable, WheelStride.SETTLE_MS)
        },
    )

    private fun effectiveWheelStride(): Int =
        if (programOwnsScroll) wheelStride.rowsPerNotch else MOUSE_WHEEL_ROWS_PER_NOTCH

    private fun noteWheelNotches(notches: Int) {
        if (programOwnsScroll) wheelStride.sent(notches)
    }

    private fun flushMouseWheel(handle: Long, col: Int, row: Int) {
        val (notches, remainder) = takeMouseWheelNotches(
            mouseWheelAccumulator,
            effectiveWheelStride(),
            MAX_WHEEL_NOTCHES_PER_EVENT,
            carryExcess = programOwnsScroll,
        )
        mouseWheelAccumulator = remainder
        if (notches == 0) return
        val button = if (notches > 0) GhosttyVt.MOUSE_BUTTON_WHEEL_DOWN else GhosttyVt.MOUSE_BUTTON_WHEEL_UP
        repeat(abs(notches)) {
            sendMouseReport(handle, GhosttyVt.MOUSE_ACTION_PRESS, button, col, row)
        }
        noteWheelNotches(notches)
    }

    /**
     * The gesture ended with rows short of a notch: send one more when they
     * are at least half a stride. A program that moves three rows per notch
     * can only land on multiples of three; truncating lost up to two rows
     * per gesture, rounding keeps it within one and a half.
     */
    private fun roundOffMouseWheel() {
        val stride = effectiveWheelStride()
        val left = mouseWheelAccumulator
        mouseWheelAccumulator = 0
        if (left == 0 || abs(left) * 2 < stride) return
        session?.withTerminal { handle ->
            if (GhosttyVt.nativeViewportState(handle) and GhosttyVt.VIEWPORT_MOUSE_TRACKING == 0) return@withTerminal
            val button = if (left > 0) GhosttyVt.MOUSE_BUTTON_WHEEL_DOWN else GhosttyVt.MOUSE_BUTTON_WHEEL_UP
            sendMouseReport(handle, GhosttyVt.MOUSE_ACTION_PRESS, button, gestureDownCol, gestureDownRow)
            noteWheelNotches(if (left > 0) 1 else -1)
        }
    }

    /** REMOTE_HOST: send row deltas to the server, which owns full history. */
    public var onRemoteScroll: ((rows: Int) -> Unit)? = null

    /**
     * A local scroll toward older output reached the top of the history the
     * engine holds (Rex: the daemon can send more).
     */
    public var onHistoryTop: (() -> Unit)? = null

    private fun scrollLocally(handle: Long, deltaRows: Int) {
        GhosttyVt.nativeScroll(handle, deltaRows)
        scrollIndicator.noteActivity()
        scheduleFrame()
        if (deltaRows < 0) {
            val bar = GhosttyVt.nativeScrollbar(handle)
            if (bar != null && bar[1] == 0L && bar[0] > bar[2]) onHistoryTop?.invoke()
        }
    }

    public var session: GhosttyTerminalSession? = null
        set(value) {
            if (field === value) return
            if (selection.isShowing) {
                selection.clear()
            }
            field?.detach(this)
            kitty.clear()
            composingText = null
            passwordInput = false
            field = value
            value?.attach(this)
            if (value != null) {
                updateGridGeometry(force = true)
            }
            scheduleFrame()
        }

    public var typeface: Typeface = Typeface.MONOSPACE
        set(value) {
            if (field == value) return
            field = value
            rebuildPaints()
            if (selection.isShowing) selection.clear()
            updateGridGeometry(force = true)
        }

    public var fontSizeRangeSp: ClosedFloatingPointRange<Float> = 8f..48f
        set(value) {
            field = value
            fontSizeSp = fontSizeSp
        }

    public var fontSizeSp: Float = DEFAULT_FONT_SIZE_SP
        set(value) {
            val clamped = value.coerceIn(fontSizeRangeSp.start, fontSizeRangeSp.endInclusive)
            if (clamped == field) return
            field = clamped
            rebuildPaints()
            if (selection.isShowing) selection.clear()
            updateGridGeometry(force = true)
        }

    /**
     * The cell at the user's font size: what this view asks a PTY for. The
     * grid may be drawn smaller (see [remoteFitScale]); hit tests and drawing
     * use [cellWidth]/[cellHeight].
     */
    public val cellSize: GhosttyCellSize
        get() = painter.baseCell

    /**
     * Below 1 while another client owns a remote grid wider than this view:
     * the grid is drawn at this fraction of the font size so every column is
     * on screen instead of the right side being cut off.
     */
    private var remoteFitScale = 1f

    internal val grid = CellGrid()
    private val painter = GridPainter(resources.displayMetrics.density)
    private val cursor = TerminalCursor()
    internal val cellWidth: Float get() = painter.cellWidth
    internal val cellHeight: Int get() = painter.cellHeight
    private val cols: Int get() = grid.cols
    private val rows: Int get() = grid.rows

    /** The remote grid the engine follows (Rex); 0 = the view's own fit. */
    private var remoteCols = 0
    private var remoteRows = 0
    private var bitmap: Bitmap? = null
    private var bitmapCanvas: Canvas? = null
    private var gridWidthPx = 0
    private var gridHeightPx = 0
    private var bitmapGridOffsetY = 0
    private var snapshotBuffer: ByteBuffer? = null

    private var lastDrawnCellHeight = 0
    private var lastDrawnGridWidth = 0

    private var combiningAccent = 0
    private var secondaryMouseButton = 0
    private var primaryMouseDown = false

    private val accessibilityManager = context.getSystemService(Context.ACCESSIBILITY_SERVICE) as AccessibilityManager
    private var accessibilityTextPending = false
    private var lastAccessibilityText: String? = null
    private val accessibilityTextRunnable = Runnable {
        accessibilityTextPending = false
        if (accessibilityManager.isEnabled) {
            session?.withTerminal { handle ->
                val text = GhosttyVt.nativeViewportText(handle)?.toString(Charsets.UTF_8)
                // Assigning an identical description invalidates the a11y
                // subtree every 500ms; TalkBack then re-reads a screen that
                // did not change.
                if (text != lastAccessibilityText) {
                    lastAccessibilityText = text
                    contentDescription = text
                }
            }
        }
    }

    private var animatorDurationScale = 1f

    private var blinkPhaseOn = true
    private var blinkScheduled = false
    private val blinkRunnable = object : Runnable {
        override fun run() {
            if (!blinkScheduled) return
            blinkPhaseOn = !blinkPhaseOn
            invalidate()
            postDelayed(this, BLINK_INTERVAL_MS)
        }
    }

    private var framePending = false
    private val frameCallback = Choreographer.FrameCallback {
        framePending = false
        renderFrame()
    }
    private val syncRetryRunnable = Runnable { scheduleFrame() }

    private var settledHeight = 0
    private var settledMaxHeight = 0
    private var settledMinHeight = 0
    private var imeInsetPx = 0
    private var transitionShiftPx = 0f
    private var transitionStartHeight = 0
    private var transitionTargetHeight = 0
    private var transitionStartedAt = 0L
    private var transitionTimeDriven = false
    private var resizeSettleScheduled = false
    private val resizeSettleRunnable = Runnable {
        resizeSettleScheduled = false
        if (transitionShiftPx != 0f && !transitionTimeDriven) {
            transitionShiftPx = transitionOffsetY
            transitionTimeDriven = true
            transitionStartedAt = SystemClock.uptimeMillis()
        }
        if (height > 0) {
            settledHeight = height
            if (imeInsetBottom() > 0) settledMinHeight = height else settledMaxHeight = height
        }
        updateGridGeometry(force = false)
    }

    private var passwordInput = false
    private var composingText: String? = null

    private var scrollAccumulator = 0f
    private val scroller = OverScroller(context)
    private var flingLastY = 0
    private var gestureDownCol = 0
    private var gestureDownRow = 0
    private val selection = TerminalSelection(this)
    private val scrollIndicator = ScrollIndicator(resources.displayMetrics.density)
    private val kitty = KittyImages()

    /** Test/diagnostic hook: visible placements decoded for the last frame. */
    internal val kittyPlacementCount: Int get() = kitty.count

    internal fun refreshKittyForTest() {
        session?.withTerminal { kitty.update(it, cellWidth, cellHeight) }
    }

    private val flingRunnable = object : Runnable {
        override fun run() {
            if (!scroller.computeScrollOffset()) {
                if (programOwnsScroll) roundOffMouseWheel()
                return
            }
            val y = scroller.currY
            scrollAccumulator += (y - flingLastY).toFloat()
            flingLastY = y
            val deltaRows = (scrollAccumulator / cellHeight).toInt()
            if (deltaRows != 0) {
                scrollAccumulator -= deltaRows * cellHeight
                session?.withTerminal {
                    scrollContent(it, deltaRows, gestureDownCol, gestureDownRow)
                } ?: return
            }
            postOnAnimation(this)
        }
    }

    private val gestureDetector = GestureDetector(
        context,
        object : GestureDetector.SimpleOnGestureListener() {
            override fun onDown(e: MotionEvent): Boolean {
                pageAccumulator = 0
                return true
            }

            override fun onSingleTapUp(e: MotionEvent): Boolean {
                val handled = session?.withTerminal { handle ->
                    if (localScrollUi && scrollIndicator.hitsJumpChip(e.x, e.y)) {
                        GhosttyVt.nativeScrollToBottom(handle)
                        scheduleFrame()
                        return@withTerminal true
                    }
                    if (selection.isShowing) {
                        selection.clear()
                        return@withTerminal true
                    }
                    false
                } ?: false
                if (handled) return true
                requestFocus()
                if (showImeOnTap) {
                    (context.getSystemService(Context.INPUT_METHOD_SERVICE) as InputMethodManager)
                        .showSoftInput(this@GhosttyTerminalView, 0)
                }
                session?.withTerminal { handle ->
                    if (GhosttyVt.nativeViewportState(handle) and GhosttyVt.VIEWPORT_MOUSE_TRACKING != 0) {
                        val col = colAt(e.x)
                        val row = rowAt(e.y)
                        sendMouseReport(handle, GhosttyVt.MOUSE_ACTION_PRESS, GhosttyVt.MOUSE_BUTTON_LEFT, col, row)
                        sendMouseReport(handle, GhosttyVt.MOUSE_ACTION_RELEASE, GhosttyVt.MOUSE_BUTTON_LEFT, col, row)
                    }
                }
                return true
            }

            override fun onLongPress(e: MotionEvent) {
                if (scaleDetector.isInProgress) return
                session?.withTerminal { handle ->
                    val col = colAt(e.x)
                    val row = rowAt(e.y)
                    performHapticFeedback(HapticFeedbackConstants.LONG_PRESS)
                    val link = GhosttyVt.nativeHyperlinkAt(handle, col, row)
                        ?.toString(Charsets.UTF_8)
                        ?: if (urlDetectionEnabled) grid.urlAt(row, col, urlPattern) else null
                    // Selecting text wins over opening a link; a link menu is
                    // only the fallback when there is nothing to select.
                    val selected = selection.selectWord(handle, col, row, e.x, e.y)
                    scheduleFrame()
                    if (selected) return@withTerminal
                    if (link != null) showLinkMenu(link) else selection.showMenu()
                }
            }

            override fun onScroll(
                e1: MotionEvent?,
                e2: MotionEvent,
                distanceX: Float,
                distanceY: Float,
            ): Boolean {
                if (scaleDetector.isInProgress) return false
                return session?.withTerminal { handle ->
                    if (e2.isFromSource(InputDevice.SOURCE_MOUSE) &&
                        GhosttyVt.nativeViewportState(handle) and GhosttyVt.VIEWPORT_MOUSE_TRACKING != 0
                    ) {
                        val col = colAt(e2.x)
                        val row = rowAt(e2.y)
                        sendMouseReport(handle, GhosttyVt.MOUSE_ACTION_MOTION, GhosttyVt.MOUSE_BUTTON_LEFT, col, row)
                        return@withTerminal true
                    }
                    scrollAccumulator += distanceY
                    val deltaRows = (scrollAccumulator / cellHeight).toInt()
                    if (deltaRows != 0) {
                        scrollAccumulator -= deltaRows * cellHeight
                        scrollContent(handle, deltaRows, gestureDownCol, gestureDownRow)
                    }
                    true
                } ?: false
            }

            override fun onFling(
                e1: MotionEvent?,
                e2: MotionEvent,
                velocityX: Float,
                velocityY: Float,
            ): Boolean {
                if (scaleDetector.isInProgress) return false
                return startFling(velocityY)
            }        },
    )

    private fun startFling(velocityY: Float): Boolean {
        val state = session?.withTerminal { GhosttyVt.nativeViewportState(it) } ?: return false
        flingLastY = 0
        val altOrMouse =
            state and (GhosttyVt.VIEWPORT_ALTERNATE_SCREEN or GhosttyVt.VIEWPORT_MOUSE_TRACKING) != 0
        if (boundedFling(scrollRouting, altOrMouse)) {
            val range = if (programOwnsScroll) {
                programFlingRangePx(rows, cellHeight)
            } else {
                flingRangePx(rows, cellHeight)
            }
            val scale = if (programOwnsScroll) PROGRAM_FLING_VELOCITY_SCALE else FLING_TRACKING_VELOCITY_SCALE
            scroller.fling(
                0,
                0,
                0,
                -(velocityY * scale).toInt(),
                0,
                0,
                -range,
                range,
            )
        } else {
            scroller.fling(0, 0, 0, -velocityY.toInt(), 0, 0, Int.MIN_VALUE, Int.MAX_VALUE)
        }
        postOnAnimation(flingRunnable)
        return true
    }

    internal fun startFlingForTest(velocityY: Float): Boolean = startFling(velocityY)

    internal fun runFlingFrameForTest() {
        flingRunnable.run()
    }

    private var pinchScale = 1f
    private var pinchLastScale = 1f
    private val scaleDetector = ScaleGestureDetector(
        context,
        object : ScaleGestureDetector.SimpleOnScaleGestureListener() {
            override fun onScaleBegin(detector: ScaleGestureDetector): Boolean {
                pinchScale = 1f
                pinchLastScale = 1f
                return true
            }

            override fun onScale(detector: ScaleGestureDetector): Boolean {
                pinchScale *= detector.scaleFactor
                val steps = ((pinchScale - pinchLastScale) / PINCH_SCALE_STEP).toInt()
                if (steps != 0) {
                    pinchLastScale += steps * PINCH_SCALE_STEP
                    fontSizeSp += steps
                    listener?.onFontSizeChanged(this@GhosttyTerminalView, fontSizeSp)
                }
                return true
            }
        },
    )

    init {
        isFocusable = true
        isFocusableInTouchMode = true
        scaleDetector.isQuickScaleEnabled = false
        readAnimatorDurationScale()
        rebuildPaints()
    }

    private fun rebuildPaints() {
        val sizePx = TypedValue.applyDimension(
            TypedValue.COMPLEX_UNIT_SP,
            fontSizeSp,
            resources.displayMetrics,
        )
        painter.setFont(typeface, sizePx, remoteFitScale)
    }

    /**
     * Picks the draw scale for a remote grid: 1 when it fits, otherwise the
     * largest scale (down to [MIN_REMOTE_FIT_SCALE]) whose measured cells fit
     * the remote columns in the view width. Returns true when it changed.
     */
    private fun updateRemoteFitScale(): Boolean {
        val wanted = if (remoteCols > 0 && width > 0 && remoteCols * painter.baseCell.widthPx > width) {
            (width / (remoteCols * painter.baseCell.widthPx)).coerceAtLeast(MIN_REMOTE_FIT_SCALE)
        } else {
            1f
        }
        if (abs(wanted - remoteFitScale) < 0.001f) return false
        remoteFitScale = wanted
        rebuildPaints()
        // Glyph advance does not scale exactly with text size.
        var guard = 0
        while (remoteFitScale > MIN_REMOTE_FIT_SCALE && remoteCols * cellWidth > width && guard++ < 8) {
            remoteFitScale = (remoteFitScale * 0.98f).coerceAtLeast(MIN_REMOTE_FIT_SCALE)
            rebuildPaints()
        }
        return true
    }

    internal fun onSessionBell() {
        if (bellHapticEnabled) performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP)
    }

    private fun sendMouseReport(handle: Long, action: Int, button: Int, col: Int, row: Int) {
        val bytes = GhosttyVt.nativeEncodeMouse(handle, action, button, col, row, 0) ?: return
        session?.sendRawInput(bytes)
    }

    private fun scrollContent(handle: Long, deltaRows: Int, col: Int, row: Int) {
        val state = GhosttyVt.nativeViewportState(handle)
        when (scrollRouting) {
            ScrollRouting.REMOTE_HOST, ScrollRouting.REMOTE_SERVER -> {
                // REMOTE_SERVER also sends rows: the daemon host-scrolls when
                // it can, otherwise it checks the foreground process before
                // typing page keys (shells must never see PgUp/PgDn).
                onRemoteScroll?.invoke(deltaRows)
                return
            }
            ScrollRouting.REMOTE_WHEEL -> {
                if (state and GhosttyVt.VIEWPORT_MOUSE_TRACKING != 0 || allowRawWheel) {
                    // Agents differ in rows per wheel notch (pi 2, qwen 3);
                    // sending one notch per gesture made them scroll 2-3x too
                    // fast. Accumulate the remainder across gestures.
                    wheelRowAccumulator += deltaRows
                    val (notches, remainder) = takeWheelNotches(
                        wheelRowAccumulator,
                        wheelRowsPerEvent,
                        MAX_WHEEL_NOTCHES_PER_EVENT,
                    )
                    wheelRowAccumulator = remainder
                    repeat(abs(notches)) {
                        sendRawWheel(if (notches > 0) 1 else -1, col, row)
                    }
                } else {
                    pageAccumulator += deltaRows
                    flushPages(force = false)
                }
                return
            }
            ScrollRouting.REMOTE_PAGE -> {
                pageAccumulator += deltaRows
                flushPages(force = false)
                return
            }
            ScrollRouting.LOCAL -> {
                scrollLocally(handle, deltaRows)
                return
            }
            ScrollRouting.AUTO -> Unit
        }
        if (state and GhosttyVt.VIEWPORT_MOUSE_TRACKING != 0) {
            mouseWheelAccumulator += deltaRows
            flushMouseWheel(handle, col, row)
            return
        }
        if (state and GhosttyVt.VIEWPORT_ALTERNATE_SCREEN != 0) {
            // 1007 (alternate scroll) is what turns a wheel into arrow keys.
            // Without it, sending arrows moves vim's cursor instead of
            // scrolling, so do nothing here; explicit Page/Wheel modes and
            // the agent matrix still provide their own transports.
            if (state and GhosttyVt.VIEWPORT_ALTERNATE_SCROLL != 0) {
                val keyCode = if (deltaRows > 0) KeyEvent.KEYCODE_DPAD_DOWN else KeyEvent.KEYCODE_DPAD_UP
                repeat(kotlin.math.min(abs(deltaRows), MAX_WHEEL_NOTCHES_PER_EVENT)) {
                    val bytes = encodeKeyTap(handle, keyCode, 0, 0, null)
                    if (bytes != null && bytes.isNotEmpty()) session?.sendRawInput(bytes)
                }
            }
            return
        }
        scrollLocally(handle, deltaRows)
    }

    private var pageAccumulator = 0
    private var wheelRowAccumulator = 0f
    private var mouseWheelAccumulator = 0

    /** One gesture must not turn a 1-row drag into a whole screenful. */
    private fun flushPages(force: Boolean) {
        val threshold = max(1, rows / 2)
        if (!force && abs(pageAccumulator) < threshold) return
        if (pageAccumulator != 0) {
            sendRawPage(pageAccumulator < 0)
            pageAccumulator = 0
        }
    }

    /** Raw SGR wheel report (xterm 1006), independent of the engine's modes. */
    private fun sendRawWheel(deltaRows: Int, col: Int, row: Int) {
        val button = if (deltaRows > 0) 65 else 64
        val cx = col.coerceAtLeast(0) + 1
        val cy = row.coerceAtLeast(0) + 1
        val bytes = "\u001b[<$button;$cx;${cy}M".toByteArray(Charsets.UTF_8)
        session?.sendRawInput(bytes)
    }

    /** xterm page keys; every audited TUI and pager understands them. */
    private fun sendRawPage(up: Boolean) {
        val bytes = (if (up) "\u001b[5~" else "\u001b[6~").toByteArray(Charsets.UTF_8)
        session?.sendRawInput(bytes)
    }

    private fun sendToSession(bytes: ByteArray, send: GhosttyTerminalSession.(ByteArray) -> Unit) {
        val activeSession = session ?: return
        if (bytes.isEmpty()) return
        if (activeSession.isFinished) {
            listener?.onFinishedSessionKey(this)
            return
        }
        if (selection.active) selection.clear()
        if (!scrollIndicator.atBottom) {
            activeSession.withTerminal { handle ->
                GhosttyVt.nativeScrollToBottom(handle)
                scheduleFrame()
            }
        }
        holdBlinkSolid()
        activeSession.send(bytes)
    }

    public fun sendText(text: CharSequence) {
        if (text.isEmpty()) return
        val meta = extraKeysState?.currentMetaState() ?: 0
        if (meta != 0 && text.length == 1) {
            val char = text[0]
            // ghostty's ctrlSeq (src/input/key_encode.zig) maps a one-byte
            // utf8 argument to its C0 byte when the logical key has none.
            val bytes = session?.withTerminal { handle ->
                encodeKeyTap(
                    handle,
                    charToKeyCode(char),
                    meta,
                    char.lowercaseChar().code,
                    char.toString().toByteArray(Charsets.UTF_8),
                )
            }
            if (bytes != null && bytes.isNotEmpty()) {
                extraKeysState?.consumeModifiers()
                sendToSession(bytes, GhosttyTerminalSession::sendRawInput)
                return
            }
        }
        sendToSession(text.toString().toByteArray(Charsets.UTF_8), GhosttyTerminalSession::sendTypedInput)
    }

    private fun encodeKeyTap(
        handle: Long,
        keyCode: Int,
        metaState: Int,
        unshiftedCodepoint: Int,
        utf8: ByteArray?,
    ): ByteArray? {
        val press = GhosttyVt.nativeEncodeKey(handle, keyCode, 1, metaState, unshiftedCodepoint, false, utf8)
        if (press == null || press.isEmpty()) return press
        val release = GhosttyVt.nativeEncodeKey(handle, keyCode, 0, metaState, unshiftedCodepoint, false, utf8)
        if (release == null || release.isEmpty()) return press
        return press + release
    }

    private fun charToKeyCode(char: Char): Int {
        val lower = char.lowercaseChar()
        return when (lower) {
            in 'a'..'z' -> KeyEvent.KEYCODE_A + (lower - 'a')
            in '0'..'9' -> KeyEvent.KEYCODE_0 + (lower - '0')
            ' ' -> KeyEvent.KEYCODE_SPACE
            '[' -> KeyEvent.KEYCODE_LEFT_BRACKET
            ']' -> KeyEvent.KEYCODE_RIGHT_BRACKET
            '-' -> KeyEvent.KEYCODE_MINUS
            '=' -> KeyEvent.KEYCODE_EQUALS
            '\\' -> KeyEvent.KEYCODE_BACKSLASH
            '/' -> KeyEvent.KEYCODE_SLASH
            '.' -> KeyEvent.KEYCODE_PERIOD
            ',' -> KeyEvent.KEYCODE_COMMA
            ';' -> KeyEvent.KEYCODE_SEMICOLON
            '\'' -> KeyEvent.KEYCODE_APOSTROPHE
            '`' -> KeyEvent.KEYCODE_GRAVE
            else -> KeyEvent.KEYCODE_UNKNOWN
        }
    }

    override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) {
        super.onSizeChanged(w, h, oldw, oldh)
        scrollIndicator.onViewSize(w, h)
        if (h <= 0) return
        // The IME changes the view height but not a remote grid: re-pan now
        // rather than on the next output frame.
        if (followCursorPan()) invalidate()
        if (bitmap == null || w != oldw) {
            if (resizeSettleScheduled) {
                resizeSettleScheduled = false
                removeCallbacks(resizeSettleRunnable)
            }
            settledHeight = h
            if (imeInsetBottom() > 0) {
                settledMinHeight = h
                settledMaxHeight = 0
            } else {
                settledMaxHeight = h
                settledMinHeight = 0
            }
            updateGridGeometry(force = false)
            transitionShiftPx = 0f
            return
        }
        if (resizeSettleScheduled) removeCallbacks(resizeSettleRunnable)
        resizeSettleScheduled = true
        postDelayed(resizeSettleRunnable, RESIZE_SETTLE_MS)
        val target = predictedHeight(h)
        if (cellSize.rowsFor(target) != rows) updateGridGeometry(force = false, gridHeight = target)
    }

    private fun updateGridGeometry(force: Boolean, gridHeight: Int = height) {
        val activeSession = session ?: return
        if (width <= 0 || gridHeight <= 0 || !activeSession.terminalAlive) return
        val size = cellSize
        if (remoteCols > 0) {
            // The remote side decides the grid. Ask for what is visible, the
            // keyboard excluded, as a local PTY would get, once the height
            // settles; render the grid the engine really has. Keeping the
            // keyboard-less size hid the top rows behind the keyboard.
            val fitCols = size.columnsFor(width)
            val fitRows = size.rowsFor(gridHeight)
            val rescaled = updateRemoteFitScale()
            val changed = remoteCols != cols || remoteRows != rows
            grid.cols = remoteCols
            grid.rows = remoteRows
            if (gridHeight == height) activeSession.resize(fitCols, fitRows, size.widthPx.roundToInt(), size.heightPx)
            if (changed || rescaled || force || bitmap == null) {
                allocateGridBuffers()
                renderFrame()
            } else {
                scheduleFrame()
            }
            return
        }
        val newCols = size.columnsFor(width)
        val newRows = size.rowsFor(gridHeight)
        val changed = newCols != cols || newRows != rows
        grid.cols = newCols
        grid.rows = newRows
        val settled = gridHeight == height
        if (changed || force || bitmap == null) {
            val viewportBefore = viewportOffset()
            if (settled) {
                activeSession.resize(cols, rows, cellWidth.roundToInt(), cellHeight)
            } else {
                activeSession.resizeTerminal(cols, rows, cellWidth.roundToInt(), cellHeight)
            }
            transitionShiftPx = (viewportOffset() - viewportBefore).toFloat() * cellHeight
            transitionTimeDriven = gridHeight == height
            transitionStartHeight = settledHeight
            transitionTargetHeight = gridHeight
            transitionStartedAt = SystemClock.uptimeMillis()
            bitmapGridOffsetY = max(0f, transitionShiftPx).toInt()
            allocateGridBuffers()
            // Choreographer runs postFrameCallback callbacks in its ANIMATION
            // phase, before layout; a callback posted from layout fires only in
            // the next frame, after this frame's onDraw has already drawn the
            // reallocated buffer.
            renderFrame()
        } else {
            if (settled) activeSession.resize(cols, rows, cellWidth.roundToInt(), cellHeight)
            scheduleFrame()
        }
    }

    private fun imeInsetBottom(): Int {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) return 0
        return rootWindowInsets?.getInsets(WindowInsets.Type.ime())?.bottom ?: 0
    }

    private fun predictedHeight(h: Int): Int {
        val ime = imeInsetBottom()
        if (ime > 0) imeInsetPx = ime
        if (h > settledHeight) {
            if (settledMaxHeight > h) return settledMaxHeight
            val grown = settledHeight + imeInsetPx
            return if (grown > h) grown else h
        }
        if (h < settledHeight) {
            if (settledMinHeight in 1..<h) return settledMinHeight
            val shrunk = settledHeight - ime
            return if (shrunk in 1..<h) shrunk else h
        }
        return h
    }

    private fun viewportOffset(): Long =
        session?.withTerminal { GhosttyVt.nativeScrollbar(it)?.get(1) } ?: 0L

    /**
     * Vertical draw/hit-test offset of the grid: the resize transition plus,
     * when the engine follows a remote grid taller than the view, a pan that
     * keeps the cursor on screen.
     */
    internal val gridOffsetY: Float
        get() = transitionOffsetY + remotePanY

    /** Rows of a taller remote grid hidden above the view, in pixels. */
    private var remotePanPx = 0

    private val remoteOverflowPx: Int
        get() = if (remoteCols > 0 && height > 0) (gridHeightPx - height).coerceAtLeast(0) else 0

    private val remotePanY: Float
        get() = -remotePanPx.coerceIn(0, remoteOverflowPx).toFloat()

    /**
     * Scrolls a taller remote grid only as far as needed to show the cursor
     * row, and holds still while the cursor stays in view. Bottom-aligning
     * instead hid the prompt after `clear` (cursor on the top row) whenever
     * the IME was up. Returns true when the pan moved.
     */
    private fun followCursorPan(): Boolean {
        val overflow = remoteOverflowPx
        var pan = remotePanPx.coerceIn(0, overflow)
        if (overflow > 0 && cursor.y in 0 until rows && cellHeight > 0) {
            val top = cursor.y * cellHeight
            val bottom = top + cellHeight
            if (top < pan) pan = top
            if (bottom > pan + height) pan = bottom - height
            pan = pan.coerceIn(0, overflow)
        }
        val moved = pan != remotePanPx
        remotePanPx = pan
        return moved
    }

    private val transitionOffsetY: Float
        get() {
            if (transitionShiftPx == 0f) return 0f
            if (!transitionTimeDriven) {
                val span = transitionTargetHeight - transitionStartHeight
                if (span == 0) return 0f
                val progress = ((height - transitionStartHeight).toFloat() / span).coerceIn(0f, 1f)
                return transitionShiftPx * (1f - progress)
            }
            val duration = IME_TRANSITION_MS * animatorDurationScale
            if (duration <= 0f) return 0f
            val remaining = 1f - ((SystemClock.uptimeMillis() - transitionStartedAt) / duration).coerceIn(0f, 1f)
            return transitionShiftPx * remaining * remaining
        }

    private fun colAt(x: Float): Int = (x / cellWidth).toInt().coerceIn(0, cols - 1)

    private fun rowAt(y: Float): Int = ((y - gridOffsetY) / cellHeight).toInt().coerceIn(0, rows - 1)

    private fun allocateGridBuffers() {
        gridWidthPx = max(1, ceil(cols * cellWidth).toInt())
        gridHeightPx = max(1, rows * cellHeight)
        val currentBitmap = bitmap
        if (currentBitmap == null || currentBitmap.height < gridHeightPx + bitmapGridOffsetY) {
            bitmapGridOffsetY = 0
        }
        if (currentBitmap == null || currentBitmap.width < gridWidthPx || currentBitmap.height < gridHeightPx) {
            val widthPx = max(gridWidthPx, currentBitmap?.width ?: 0)
            val heightPx = max(gridHeightPx, currentBitmap?.height ?: 0)
            bitmap = Bitmap.createBitmap(widthPx, heightPx, Bitmap.Config.ARGB_8888).also {
                bitmapCanvas = Canvas(it).apply {
                    drawColor(painter.defaultBackground)
                    if (currentBitmap != null) drawBitmap(currentBitmap, 0f, 0f, null)
                }
            }
        }
        val capacity = HEADER_BYTES +
            rows * (CellGrid.ROW_HEADER_BYTES + cols * CellGrid.CELL_RECORD_BYTES + cols * TEXT_UNITS_PER_CELL * 2 + 4)
        if ((snapshotBuffer?.capacity() ?: 0) < capacity) {
            snapshotBuffer = ByteBuffer.allocateDirect(capacity).order(ByteOrder.LITTLE_ENDIAN)
        }
        grid.allocate()
    }

    private val kittyTickRunnable = Runnable { scheduleFrame() }

    /** The session took a remote grid (Rex `size`): render exactly that grid. */
    internal fun onRemoteGrid(columns: Int, rows: Int) {
        if (columns == remoteCols && rows == remoteRows) return
        remoteCols = columns
        remoteRows = rows
        updateGridGeometry(force = true)
    }

    /** A snapshot replaced the terminal: every cell is new. */
    internal fun onTerminalReplaced() {
        session?.withTerminal { GhosttyVt.nativeForceFullRepaint(it) }
        updateGridGeometry(force = true)
        scheduleFrame()
    }

    internal fun noteScrollActivity() = scrollIndicator.noteActivity()

    internal fun scheduleFrame() {
        if (framePending || !isAttachedToWindow) return
        framePending = true
        Choreographer.getInstance().postFrameCallback(frameCallback)
    }

    /**
     * Records the current frame (cursor shown) as a [android.graphics.Picture]
     * for a transition overlay. Nothing is rasterised or copied: the picture
     * references the grid bitmap, which stops changing once the session is
     * detached, so it costs a few draw ops instead of a full-screen
     * allocation and blit on the tap frame.
     * Only valid while this view's grid bitmap is not rendered into again.
     */
    public fun captureFramePicture(): android.graphics.Picture? {
        if (width <= 0 || height <= 0) return null
        val wasBlinkOn = blinkPhaseOn
        blinkPhaseOn = true
        return try {
            android.graphics.Picture().also { picture ->
                draw(picture.beginRecording(width, height))
                picture.endRecording()
            }
        } finally {
            blinkPhaseOn = wasBlinkOn
        }
    }

    private fun renderFrame() {
        val buffer = snapshotBuffer ?: return
        val canvas = bitmapCanvas ?: return
        session?.withTerminal { handle ->
            // Images composite into the persistent bitmap; a partial dirty
            // frame would stamp them over already-drawn glyphs. Full frames
            // also erase deleted images.
            if (!kitty.isEmpty()) GhosttyVt.nativeForceFullRepaint(handle)
            val rowCount = GhosttyVt.nativeSnapshot(handle, buffer)
            if (rowCount == SNAPSHOT_SYNC_DEFERRED) {
                removeCallbacks(syncRetryRunnable)
                postDelayed(syncRetryRunnable, SYNC_OUTPUT_RETRY_MS)
                return
            }
            if (rowCount < 0) return
            GhosttyVt.nativeScrollbar(handle)?.let(scrollIndicator::update)

            buffer.position(0)
            val version = buffer.int
            if (version != SNAPSHOT_VERSION) {
                Log.e(TAG, "snapshot version $version != $SNAPSHOT_VERSION; dropping frame")
                return
            }
            val dirtyKind = buffer.int
            val snapshotCols = buffer.int
            buffer.int
            painter.defaultBackground = buffer.int
            painter.defaultForeground = buffer.int
            cursor.previousY = cursor.y
            cursor.x = buffer.int
            cursor.y = buffer.int
            grid.resetDirty()
            cursor.style = buffer.int
            cursor.visible = buffer.int != 0
            buffer.int
            cursor.blinks = buffer.int != 0
            cursor.color = buffer.int
            val truncated = buffer.int != 0
            passwordInput = buffer.int != 0
            syncBlinkTimer()

            val save = canvas.save()
            canvas.translate(0f, bitmapGridOffsetY.toFloat())
            canvas.clipRect(0, 0, gridWidthPx, gridHeightPx)
            if (dirtyKind == DIRTY_FULL) canvas.drawColor(painter.defaultBackground)
            val hadKittyImages = !kitty.isEmpty()
            kitty.update(handle, cellWidth, cellHeight)
            if (!hadKittyImages && !kitty.isEmpty()) {
                // First frame that sees an image may have been partial; force
                // one full repaint so below-text pixels are composited cleanly.
                scheduleFrame()
            }
            // Schedule the animation's next frame through renderFrame (the
            // old postInvalidateDelayed only repainted cached bitmaps, so an
            // animated image froze after its first frame).
            if (!kitty.isEmpty()) {
                val now = SystemClock.uptimeMillis()
                val nextFrame = GhosttyVt.nativeKittyTick(handle, now)
                if (nextFrame > now) {
                    removeCallbacks(kittyTickRunnable)
                    postDelayed(kittyTickRunnable, (nextFrame - now).coerceIn(16L, 1_000L))
                }
            }
            // Ghostty layers: 0 below cell backgrounds, 1 below text, 2 above
            // text. Kitty images drawn into the bitmap must be composited
            // between the background and glyph passes; drawing them after the
            // bitmap put them over the text.
            val hasLayer0 = kitty.hasLayer(0)
            val hasLayer1 = kitty.hasLayer(1)
            if (hasLayer0 || hasLayer1) {
                val rowsStart = buffer.position()
                if (hasLayer0) kitty.draw(canvas, 0f, layer = 0, gridWidthPx, gridHeightPx)
                repeat(rowCount) { drawRow(buffer, canvas, snapshotCols, text = false, fillDefault = !hasLayer0) }
                buffer.position(rowsStart)
                if (hasLayer1) kitty.draw(canvas, 0f, layer = 1, gridWidthPx, gridHeightPx)
                repeat(rowCount) { drawRow(buffer, canvas, snapshotCols, background = false) }
            } else {
                repeat(rowCount) { drawRow(buffer, canvas, snapshotCols) }
            }
            canvas.restoreToCount(save)
            selection.onFrame()
            // Paint only the rows the engine marked dirty. The persistent
            // bitmap still holds every other row, so a full-surface blit was
            // pure fill cost on an echoed keystroke. Selection handles, kitty
            // layers, smooth transitions and geometry changes need the whole
            // view, so they keep the old full invalidate path.
            val panMoved = followCursorPan()
            wheelStride.frameDrawn()
            val canPartial = !panMoved && dirtyKind != DIRTY_FULL && rowCount > 0 &&
                kitty.isEmpty() && !selection.active &&
                scrollIndicator.atBottom &&
                transitionShiftPx == 0f &&
                lastDrawnCellHeight == cellHeight && lastDrawnGridWidth == gridWidthPx
            if (canPartial) {
                val offset = gridOffsetY - bitmapGridOffsetY
                val band = dirtyPaintBand(
                    full = false,
                    rowCount = rowCount,
                    dirtyMinRow = grid.dirtyMinRow,
                    dirtyMaxRow = grid.dirtyMaxRow,
                    cursorY = cursor.y,
                    previousCursorY = cursor.previousY,
                    cellHeight = cellHeight,
                    gridOffsetY = offset,
                    viewHeight = height,
                )
                if (band != null) invalidate(0, band.top, width, band.bottom) else invalidate()
            } else {
                invalidate()
            }
            lastDrawnCellHeight = cellHeight
            lastDrawnGridWidth = gridWidthPx

            if (accessibilityManager.isEnabled && rowCount > 0 && !accessibilityTextPending) {
                accessibilityTextPending = true
                postDelayed(accessibilityTextRunnable, ACCESSIBILITY_TEXT_DELAY_MS)
            }

            if (truncated) {
                snapshotBuffer = ByteBuffer.allocateDirect(buffer.capacity() * 2)
                    .order(ByteOrder.LITTLE_ENDIAN)
                scheduleFrame()
            }
        }
    }

    private fun drawRow(
        buffer: ByteBuffer,
        canvas: Canvas,
        snapshotCols: Int,
        background: Boolean = true,
        text: Boolean = true,
        fillDefault: Boolean = true,
    ) {
        val row = grid.readRow(
            buffer,
            snapshotCols,
            painter.defaultForeground,
            painter.defaultBackground,
            session?.selectionForeground,
            session?.selectionBackground,
        )
        if (row < 0) return
        val drawnCols = minOf(snapshotCols, cols)
        if (background) painter.drawBackground(canvas, grid, row, drawnCols, fillDefault)
        if (text) painter.drawText(canvas, grid, row, drawnCols)
    }

    public fun pasteFromClipboard() {
        val activeSession = session ?: return
        if (!activeSession.terminalAlive) return
        val text = activeSession.readClipboardText()
        if (text.isNullOrEmpty()) return
        val bytes = text.toByteArray(Charsets.UTF_8)
        if (GhosttyVt.nativeIsPasteSafe(bytes)) {
            sendPaste(bytes)
            return
        }
        uiHandler.confirmUnsafePaste(context) { sendPaste(bytes) }
    }

    private fun sendPaste(bytes: ByteArray) {
        val encoded = session?.withTerminal { GhosttyVt.nativeEncodePaste(it, bytes) } ?: return
        if (selection.active) selection.clear() else selection.closeMenu()
        sendToSession(encoded, GhosttyTerminalSession::sendRawInput)
    }

    private fun readAnimatorDurationScale() {
        animatorDurationScale = AndroidSettings.Global.getFloat(
            context.contentResolver,
            AndroidSettings.Global.ANIMATOR_DURATION_SCALE,
            1f,
        )
    }

    private fun syncBlinkTimer() {
        val wants = cursor.blinks && cursor.visible && isAttachedToWindow && hasWindowFocus() &&
            animatorDurationScale != 0f
        if (wants && !blinkScheduled) {
            blinkScheduled = true
            postDelayed(blinkRunnable, BLINK_INTERVAL_MS)
        } else if (!wants && blinkScheduled) {
            blinkScheduled = false
            removeCallbacks(blinkRunnable)
            if (!blinkPhaseOn) {
                blinkPhaseOn = true
                invalidate()
            }
        }
    }

    private fun holdBlinkSolid() {
        if (!blinkPhaseOn) {
            blinkPhaseOn = true
            invalidate()
        }
        if (blinkScheduled) {
            removeCallbacks(blinkRunnable)
            postDelayed(blinkRunnable, BLINK_INTERVAL_MS)
        }
    }

    override fun onWindowFocusChanged(hasWindowFocus: Boolean) {
        super.onWindowFocusChanged(hasWindowFocus)
        readAnimatorDurationScale()
        syncBlinkTimer()
        session?.sendFocus(hasWindowFocus)
        applyImeRequest()
    }

    override fun onFocusChanged(gainFocus: Boolean, direction: Int, previouslyFocusedRect: Rect?) {
        super.onFocusChanged(gainFocus, direction, previouslyFocusedRect)
        if (gainFocus) applyImeRequest()
    }

    override fun onApplyWindowInsets(insets: WindowInsets): WindowInsets {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            if (insets.isVisible(WindowInsets.Type.ime())) imeRequestedUntil = 0L else applyImeRequest()
        }
        return super.onApplyWindowInsets(insets)
    }

    // Focus moving off a screen that is being popped dispatches a hide, which
    // cancels a show issued in the same frame.
    public fun showIme() {
        imeRequestedUntil = SystemClock.uptimeMillis() + IME_REQUEST_TIMEOUT_MS
        requestFocus()
        applyImeRequest()
    }

    private fun applyImeRequest() {
        if (SystemClock.uptimeMillis() > imeRequestedUntil) return
        if (!isAttachedToWindow || !isFocused || !hasWindowFocus()) return
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            windowInsetsController?.show(WindowInsets.Type.ime())
        } else {
            (context.getSystemService(Context.INPUT_METHOD_SERVICE) as InputMethodManager)
                .showSoftInput(this, 0)
        }
    }

    override fun onAttachedToWindow() {
        super.onAttachedToWindow()
        syncBlinkTimer()
        scheduleFrame()
    }

    override fun onDetachedFromWindow() {
        super.onDetachedFromWindow()
        syncBlinkTimer()
        if (framePending) {
            Choreographer.getInstance().removeFrameCallback(frameCallback)
            framePending = false
        }
        if (resizeSettleScheduled) {
            resizeSettleScheduled = false
            removeCallbacks(resizeSettleRunnable)
            updateGridGeometry(force = false)
        }
        scroller.abortAnimation()
        removeCallbacks(flingRunnable)
        removeCallbacks(syncRetryRunnable)
        removeCallbacks(kittyTickRunnable)
        removeCallbacks(accessibilityTextRunnable)
        accessibilityTextPending = false
        selection.dismissMagnifier()
        selection.closeMenu()
    }

    override fun onInitializeAccessibilityNodeInfo(info: AccessibilityNodeInfo) {
        super.onInitializeAccessibilityNodeInfo(info)
        info.className = "android.widget.TextView"
        contentDescription?.let { info.contentDescription = it }
    }

    override fun isOpaque(): Boolean = true

    override fun onDraw(canvas: Canvas) {
        // Compose's AndroidViewsHandler does not clip child views, and this
        // view paints a full-canvas background plus keyboard-transition
        // offsets. Clip to our own bounds or the background bleeds over the
        // Compose chrome above (tab rail) and the first grid row lands
        // off-screen.
        val root = canvas.save()
        canvas.clipRect(0f, 0f, width.toFloat(), height.toFloat())
        canvas.drawColor(painter.defaultBackground)
        val bitmapSave = canvas.save()
        canvas.translate(0f, gridOffsetY - bitmapGridOffsetY)
        canvas.clipRect(0, 0, gridWidthPx, gridHeightPx + bitmapGridOffsetY)
        bitmap?.let { canvas.drawBitmap(it, 0f, 0f, null) }
        canvas.restoreToCount(bitmapSave)
        kitty.draw(canvas, gridOffsetY, layer = 2, gridWidthPx, gridHeightPx)
        val save = canvas.save()
        canvas.translate(0f, gridOffsetY)
        canvas.clipRect(0, 0, gridWidthPx, gridHeightPx)
        if (!cursor.blinks || !blinkScheduled || blinkPhaseOn) painter.drawCursor(canvas, grid, cursor)
        composingText?.let { painter.drawComposingText(canvas, it, cols, cursor) }
        if (passwordInput) painter.drawPasswordIndicator(canvas, cols, cursor)
        canvas.restoreToCount(save)
        if (transitionShiftPx != 0f) {
            if (abs(gridOffsetY) < 1f) {
                transitionShiftPx = 0f
            } else if (transitionTimeDriven) {
                postInvalidateOnAnimation()
            }
        }
        selection.drawHandles(canvas)
        if (localScrollUi) {
            if (scrollIndicator.drawBar(canvas, width, height)) invalidate()
            scrollIndicator.drawJumpChip(canvas)
        }
        canvas.restoreToCount(root)
    }

    override fun onGenericMotionEvent(event: MotionEvent): Boolean {
        if (event.actionMasked == MotionEvent.ACTION_SCROLL) {
            val vertical = event.getAxisValue(MotionEvent.AXIS_VSCROLL)
            if (vertical != 0f) {
                val handled = session?.withTerminal { handle ->
                    val col = colAt(event.x)
                    val row = rowAt(event.y)
                    scrollContent(handle, if (vertical > 0f) -WHEEL_SCROLL_ROWS else WHEEL_SCROLL_ROWS, col, row)
                    // A mouse/trackpad has no ACTION_UP to flush the page
                    // accumulator, so one wheel notch is the whole gesture.
                    if (scrollRouting == ScrollRouting.REMOTE_PAGE) flushPages(force = true)
                    true
                } ?: false
                if (handled) return true
            }
        }
        return super.onGenericMotionEvent(event)
    }

    override fun onTouchEvent(event: MotionEvent): Boolean {
        if ((event.actionMasked == MotionEvent.ACTION_UP ||
                event.actionMasked == MotionEvent.ACTION_CANCEL) &&
            scrollRouting == ScrollRouting.REMOTE_PAGE
        ) {
            flushPages(force = true)
        }
        if ((event.actionMasked == MotionEvent.ACTION_UP ||
                event.actionMasked == MotionEvent.ACTION_CANCEL) &&
            programOwnsScroll
        ) {
            // After the gesture detector had its say (a fling keeps the rows).
            post { if (scroller.isFinished) roundOffMouseWheel() }
        }
        if (event.isFromSource(InputDevice.SOURCE_MOUSE)) {
            if (handleSecondaryMouse(event)) return true
            if (!selection.active && handlePrimaryMouse(event)) return true
        }
        if (event.actionMasked == MotionEvent.ACTION_DOWN) {
            scroller.abortAnimation()
            wheelRowAccumulator = 0f
            mouseWheelAccumulator = 0
            gestureDownCol = colAt(event.x)
            gestureDownRow = rowAt(event.y)
        }
        scaleDetector.onTouchEvent(event)
        if (scaleDetector.isInProgress) {
            selection.cancelDrag()
            gestureDetector.onTouchEvent(event)
            return true
        }
        if (selection.active && selection.onTouch(event)) return true
        return gestureDetector.onTouchEvent(event) || super.onTouchEvent(event)
    }

    /**
     * Primary-button press/drag/release in mouse-tracking mode. The tap path
     * used to synthesize PRESS+RELEASE at the up position, so a real mouse
     * drag reached the app as motion without a press and never released.
     */
    private fun handlePrimaryMouse(event: MotionEvent): Boolean {
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                if (event.buttonState and MotionEvent.BUTTON_PRIMARY == 0) return false
                var tracked = false
                session?.withTerminal { handle ->
                    if (GhosttyVt.nativeViewportState(handle) and GhosttyVt.VIEWPORT_MOUSE_TRACKING == 0) {
                        return@withTerminal
                    }
                    val col = colAt(event.x)
                    val row = rowAt(event.y)
                    sendMouseReport(handle, GhosttyVt.MOUSE_ACTION_PRESS, GhosttyVt.MOUSE_BUTTON_LEFT, col, row)
                    tracked = true
                }
                if (tracked) {
                    primaryMouseDown = true
                    scroller.abortAnimation()
                    requestFocus()
                    gestureDownCol = colAt(event.x)
                    gestureDownRow = rowAt(event.y)
                }
                return tracked
            }
            MotionEvent.ACTION_MOVE -> {
                if (!primaryMouseDown) return false
                session?.withTerminal { handle ->
                    val col = colAt(event.x)
                    val row = rowAt(event.y)
                    sendMouseReport(handle, GhosttyVt.MOUSE_ACTION_MOTION, GhosttyVt.MOUSE_BUTTON_LEFT, col, row)
                }
                return true
            }
            MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                if (!primaryMouseDown) return false
                primaryMouseDown = false
                session?.withTerminal { handle ->
                    val col = colAt(event.x)
                    val row = rowAt(event.y)
                    sendMouseReport(handle, GhosttyVt.MOUSE_ACTION_RELEASE, GhosttyVt.MOUSE_BUTTON_LEFT, col, row)
                }
                return true
            }
        }
        return false
    }

    private fun handleSecondaryMouse(event: MotionEvent): Boolean {
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                val button = when {
                    event.buttonState and MotionEvent.BUTTON_SECONDARY != 0 -> GhosttyVt.MOUSE_BUTTON_RIGHT
                    event.buttonState and MotionEvent.BUTTON_TERTIARY != 0 -> GhosttyVt.MOUSE_BUTTON_MIDDLE
                    else -> return false
                }
                val col = colAt(event.x)
                val row = rowAt(event.y)
                val tracked = session?.withTerminal { handle ->
                    if (GhosttyVt.nativeViewportState(handle) and GhosttyVt.VIEWPORT_MOUSE_TRACKING == 0) {
                        return@withTerminal false
                    }
                    sendMouseReport(handle, GhosttyVt.MOUSE_ACTION_PRESS, button, col, row)
                    true
                } ?: false
                if (tracked) {
                    secondaryMouseButton = button
                    return true
                }
                if (button == GhosttyVt.MOUSE_BUTTON_RIGHT) {
                    selection.pressedAt(col, row)
                    selection.showMenu()
                } else {
                    pasteFromClipboard()
                }
                return true
            }
            MotionEvent.ACTION_MOVE -> {
                if (secondaryMouseButton == 0) return false
                session?.withTerminal { handle ->
                    val col = colAt(event.x)
                    val row = rowAt(event.y)
                    sendMouseReport(handle, GhosttyVt.MOUSE_ACTION_MOTION, secondaryMouseButton, col, row)
                }
                return true
            }
            MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                if (secondaryMouseButton == 0) return false
                val releasedButton = secondaryMouseButton
                secondaryMouseButton = 0
                session?.withTerminal { handle ->
                    val col = colAt(event.x)
                    val row = rowAt(event.y)
                    sendMouseReport(handle, GhosttyVt.MOUSE_ACTION_RELEASE, releasedButton, col, row)
                }
                return true
            }
        }
        return false
    }

    override fun onCheckIsTextEditor(): Boolean = true

    override fun onCreateInputConnection(outAttrs: EditorInfo): InputConnection {
        // Gboard treats a TYPE_NULL field as one it cannot read back: it sends
        // Latin keystrokes and backspace as KeyEvents instead of replaying
        // deleteSurroundingText + commitText against its own copy of the
        // committed text, which drifts from the terminal after the first
        // echo, autocorrect or auto-space.
        outAttrs.inputType = if (enforceCharBasedInput) {
            InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD or InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
        } else {
            InputType.TYPE_NULL
        }
        outAttrs.imeOptions = EditorInfo.IME_ACTION_NONE or
            EditorInfo.IME_FLAG_NO_FULLSCREEN or
            EditorInfo.IME_FLAG_NO_EXTRACT_UI
        return TerminalInputConnection(this)
    }

    override fun onKeyPreIme(keyCode: Int, event: KeyEvent): Boolean {
        if (keyCode == KeyEvent.KEYCODE_BACK && (selection.isShowing)) {
            if (event.action == KeyEvent.ACTION_DOWN) selection.clear()
            return true
        }
        return super.onKeyPreIme(keyCode, event)
    }

    override fun onKeyDown(keyCode: Int, event: KeyEvent): Boolean = handleKeyEvent(event) || super.onKeyDown(keyCode, event)

    override fun onKeyUp(keyCode: Int, event: KeyEvent): Boolean = handleKeyEvent(event) || super.onKeyUp(keyCode, event)

    internal fun handleKeyEvent(event: KeyEvent): Boolean {
        val activeSession = session ?: return false
        if (!activeSession.terminalAlive) return false
        if (activeSession.isFinished) {
            if (event.isSystem) return false
            if (event.action == KeyEvent.ACTION_DOWN) listener?.onFinishedSessionKey(this)
            return true
        }
        @Suppress("DEPRECATION")
        if (event.action == KeyEvent.ACTION_MULTIPLE && event.characters != null) {
            sendText(event.characters)
            return true
        }
        val action = when (event.action) {
            KeyEvent.ACTION_DOWN -> if (event.repeatCount > 0) 2 else 1
            KeyEvent.ACTION_UP -> 0
            else -> return false
        }
        if (action != 0 && event.isShiftPressed &&
            (event.keyCode == KeyEvent.KEYCODE_PAGE_UP || event.keyCode == KeyEvent.KEYCODE_PAGE_DOWN)
        ) {
            val deltaRows = if (event.keyCode == KeyEvent.KEYCODE_PAGE_UP) -rows else rows
            activeSession.withTerminal { GhosttyVt.nativeScroll(it, deltaRows) }
            scrollIndicator.noteActivity()
            scheduleFrame()
            return true
        }
        val isModifierKey = when (event.keyCode) {
            KeyEvent.KEYCODE_SHIFT_LEFT, KeyEvent.KEYCODE_SHIFT_RIGHT,
            KeyEvent.KEYCODE_CTRL_LEFT, KeyEvent.KEYCODE_CTRL_RIGHT,
            KeyEvent.KEYCODE_ALT_LEFT, KeyEvent.KEYCODE_ALT_RIGHT,
            KeyEvent.KEYCODE_META_LEFT, KeyEvent.KEYCODE_META_RIGHT,
            KeyEvent.KEYCODE_CAPS_LOCK,
            -> true
            else -> false
        }
        val stickyMeta = if (action == 1 && !isModifierKey) extraKeysState?.currentMetaState() ?: 0 else 0
        val metaState = event.metaState or stickyMeta
        var unicodeMask = KeyEvent.META_CTRL_MASK or KeyEvent.META_META_MASK
        if (metaState and KeyEvent.META_ALT_RIGHT_ON == 0) {
            unicodeMask = unicodeMask or KeyEvent.META_ALT_ON or KeyEvent.META_ALT_LEFT_ON
        }
        var unicode = event.getUnicodeChar(metaState and unicodeMask.inv())
        var composing = false
        if (unicode and KeyCharacterMap.COMBINING_ACCENT != 0) {
            if (action == 1) combiningAccent = unicode and KeyCharacterMap.COMBINING_ACCENT_MASK
            composing = true
            unicode = 0
        } else if (combiningAccent != 0 && action == 1 && unicode != 0) {
            val combined = KeyCharacterMap.getDeadChar(combiningAccent, unicode)
            if (combined > 0) unicode = combined
            combiningAccent = 0
        }
        val utf8 = if (unicode != 0) String(Character.toChars(unicode)).toByteArray(Charsets.UTF_8) else null
        val unshifted = event.getUnicodeChar(0)
        val bytes = activeSession.withTerminal { handle ->
            GhosttyVt.nativeEncodeKey(
                handle,
                event.keyCode,
                action,
                metaState,
                unshifted,
                composing,
                utf8,
            )
        } ?: return false
        if (bytes.isEmpty()) return false
        if (stickyMeta != 0) extraKeysState?.consumeModifiers()
        sendToSession(bytes, GhosttyTerminalSession::sendRawInput)
        return true
    }

    private fun showLinkMenu(url: String) {
        uiHandler.showLinkMenu(
            context,
            url,
            openLink = {
                try {
                    context.startActivity(
                        Intent(Intent.ACTION_VIEW, Uri.parse(url))
                            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
                    )
                } catch (e: ActivityNotFoundException) {
                    Log.w(TAG, "no activity for $url", e)
                }
            },
            copyUrl = {
                (context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager)
                    .setPrimaryClip(ClipData.newPlainText(null, url))
            },
        )
    }

    internal fun updateComposingText(text: String?) {
        val newText = text?.takeIf { it.isNotEmpty() }
        if (composingText == newText) return
        composingText = newText
        invalidate()
    }

    public companion object {
        /** xterm convention: one wheel notch advances about three rows. */
        private const val MOUSE_WHEEL_ROWS_PER_NOTCH = 3
        /** A fling can carry hundreds of rows; cap input per frame so the
         *  remote app is not flooded (it kept scrolling after the finger). */
        private const val MAX_WHEEL_NOTCHES_PER_EVENT = 4

        public const val DEFAULT_FONT_SIZE_SP: Float = 14f
        private const val MIN_REMOTE_FIT_SCALE: Float = 0.35f

        public fun measureCellSize(
            typeface: Typeface,
            fontSizeSp: Float,
            displayMetrics: DisplayMetrics,
        ): GhosttyCellSize {
            val paint = Paint(Paint.ANTI_ALIAS_FLAG)
            paint.typeface = typeface
            paint.textSize = TypedValue.applyDimension(
                TypedValue.COMPLEX_UNIT_SP,
                fontSizeSp,
                displayMetrics,
            )
            return GridPainter.measureCellSize(paint)
        }

        private const val TAG = "GhosttyTerminalView"
        private const val PINCH_SCALE_STEP = 0.1f
        private const val BLINK_INTERVAL_MS = 600L
        private const val WHEEL_SCROLL_ROWS = 3
        private const val FLING_TRACKING_VELOCITY_SCALE = 0.25f
        private const val PROGRAM_FLING_VELOCITY_SCALE = 0.7f
        private const val ACCESSIBILITY_TEXT_DELAY_MS = 500L

        private const val SNAPSHOT_VERSION = 2
        private const val HEADER_BYTES = 60
        private const val TEXT_UNITS_PER_CELL = 32
        private const val DIRTY_FULL = 2
        private const val SNAPSHOT_SYNC_DEFERRED = -2

        private const val SYNC_OUTPUT_RETRY_MS = 32L
        private const val IME_REQUEST_TIMEOUT_MS = 1000L
        private const val IME_TRANSITION_MS = 250f
        private const val RESIZE_SETTLE_MS = 48L

    }
}
