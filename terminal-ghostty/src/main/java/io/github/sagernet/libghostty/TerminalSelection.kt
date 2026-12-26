package io.github.sagernet.libghostty

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.graphics.Canvas
import android.graphics.Rect
import android.graphics.drawable.Drawable
import android.os.Build
import android.util.TypedValue
import android.view.ActionMode
import android.view.Menu
import android.view.MenuItem
import android.view.MotionEvent
import android.view.View
import android.view.ViewConfiguration
import android.widget.Magnifier
import kotlin.math.hypot

/**
 * Text selection on [view]: the drag handles, the magnifier and the floating
 * menu. The engine holds the selected range; the grid reports where it is on
 * screen after each frame.
 */
internal class TerminalSelection(private val view: GhosttyTerminalView) {
    private val grid get() = view.grid

    var active = false
        private set
    private var menu: ActionMode? = null

    /** A selection or its menu is up. */
    val isShowing: Boolean
        get() = active || menu != null

    private var dragging = HANDLE_NONE
    private var anchorCol = 0
    private var anchorRow = 0
    private var anchorPending = false
    private var biasRows = 0
    private var pastSlop = false
    private var longPressX = 0f
    private var longPressY = 0f

    /** Where the menu goes when nothing is selected. */
    private var lastPressCol = 0
    private var lastPressRow = 0

    private val touchSlop = ViewConfiguration.get(view.context).scaledTouchSlop
    private val handleStart = resolveHandleDrawable(android.R.attr.textSelectHandleLeft)
    private val handleEnd = resolveHandleDrawable(android.R.attr.textSelectHandleRight)
    private val magnifier = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) Magnifier(view) else null

    fun dismissMagnifier() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) magnifier?.dismiss()
    }

    fun closeMenu() {
        menu?.finish()
    }

    /** A frame arrived: the selection may be gone, or the menu needs to move. */
    fun onFrame() {
        if (!active) return
        if (grid.selectionBounds() == null) clear() else updateMenuPosition()
    }

    fun pressedAt(col: Int, row: Int) {
        lastPressCol = col
        lastPressRow = row
    }

    /** Long press: selects the word under it and starts dragging its end. */
    fun selectWord(handle: Long, col: Int, row: Int, x: Float, y: Float): Boolean {
        pressedAt(col, row)
        // Drop cached row ranges so the first drag cannot adopt the previous
        // selection's anchor before the new frame lands.
        grid.forgetSelection()
        active = GhosttyVt.nativeSelectWord(handle, col, row)
        if (!active) return false
        dragging = HANDLE_END
        // The word already extends before the pressed cell; anchoring at the
        // press point dropped that prefix as soon as the user dragged.
        anchorCol = col
        anchorRow = row
        anchorPending = true
        biasRows = 0
        pastSlop = false
        longPressX = x
        longPressY = y
        return true
    }

    /** A pinch began. */
    fun cancelDrag() {
        if (dragging == HANDLE_NONE) return
        dragging = HANDLE_NONE
        dismissMagnifier()
        updateMenuPosition()
    }

    /** Dragging a handle; false leaves the event to the gesture detector. */
    fun onTouch(event: MotionEvent): Boolean {
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                dragging = hitTestHandle(event.x, event.y)
                if (dragging != HANDLE_NONE) {
                    pastSlop = true
                    hideMenuForDrag()
                    return true
                }
            }
            MotionEvent.ACTION_POINTER_DOWN -> cancelDrag()
            MotionEvent.ACTION_MOVE -> if (dragging != HANDLE_NONE) {
                if (anchorPending) {
                    // grid.selectionBounds() is filled by the render pass; the
                    // long-press runs before that frame, so the first move
                    // is the earliest reliable point to read the word start.
                    val bounds = grid.selectionBounds()
                    if (bounds != null) {
                        anchorCol = bounds.topCol
                        anchorRow = bounds.top
                        anchorPending = false
                    }
                }
                if (!pastSlop) {
                    if (hypot(event.x - longPressX, event.y - longPressY) < touchSlop) return true
                    pastSlop = true
                }
                dragSelection(event.x, event.y)
                return true
            }
            MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL ->
                if (dragging != HANDLE_NONE) {
                    dragging = HANDLE_NONE
                    anchorPending = false
                    dismissMagnifier()
                    if (menu != null) updateMenuPosition() else showMenu()
                    return true
                }
        }
        return false
    }

    fun clear() {
        view.session?.withTerminal { GhosttyVt.nativeClearSelection(it) }
        active = false
        dragging = HANDLE_NONE
        menu?.finish()
        view.scheduleFrame()
    }

    private fun selectAll() {
        val selected = view.session?.withTerminal { GhosttyVt.nativeSelectAll(it) } ?: return
        if (selected) {
            active = true
            view.scheduleFrame()
            menu?.invalidate()
        }
    }

    private fun copy() {
        val bytes = view.session?.withTerminal { GhosttyVt.nativeSelectionText(it) } ?: return
        val clipboard = view.context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
        clipboard.setPrimaryClip(ClipData.newPlainText(null, String(bytes, Charsets.UTF_8)))
        clear()
    }

    /** The floating copy/paste menu at the selection, or at the last press. */
    fun showMenu() {
        val current = menu
        if (current != null) {
            current.invalidate()
            updateMenuPosition()
            return
        }
        menu = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
            view.startActionMode(
                object : ActionMode.Callback2() {
                    override fun onCreateActionMode(mode: ActionMode, menu: Menu): Boolean =
                        createMenu(menu)

                    override fun onPrepareActionMode(mode: ActionMode, menu: Menu): Boolean =
                        prepareMenu(menu)

                    override fun onActionItemClicked(mode: ActionMode, item: MenuItem): Boolean =
                        onMenuItem(item)

                    override fun onDestroyActionMode(mode: ActionMode) {
                        menu = null
                    }

                    override fun onGetContentRect(mode: ActionMode, view: View, outRect: Rect) {
                        outRect.set(selectionContentRect())
                    }
                },
                ActionMode.TYPE_FLOATING,
            )
        } else {
            view.startActionMode(
                object : ActionMode.Callback {
                    override fun onCreateActionMode(mode: ActionMode, menu: Menu): Boolean =
                        createMenu(menu)

                    override fun onPrepareActionMode(mode: ActionMode, menu: Menu): Boolean =
                        prepareMenu(menu)

                    override fun onActionItemClicked(mode: ActionMode, item: MenuItem): Boolean =
                        onMenuItem(item)

                    override fun onDestroyActionMode(mode: ActionMode) {
                        menu = null
                    }
                },
            )
        }
    }

    private fun createMenu(items: Menu): Boolean {
        items.add(Menu.NONE, MENU_COPY, 0, android.R.string.copy)
        items.add(Menu.NONE, MENU_PASTE, 1, android.R.string.paste)
        items.add(Menu.NONE, MENU_SELECT_ALL, 2, android.R.string.selectAll)
        return true
    }

    private fun prepareMenu(items: Menu): Boolean {
        items.findItem(MENU_COPY)?.isVisible = active
        return true
    }

    private fun onMenuItem(item: MenuItem): Boolean {
        when (item.itemId) {
            MENU_COPY -> copy()
            MENU_PASTE -> view.pasteFromClipboard()
            MENU_SELECT_ALL -> selectAll()
            else -> return false
        }
        return true
    }

    fun updateMenuPosition() {
        val mode = menu ?: return
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) mode.invalidateContentRect()
    }

    private fun hideMenuForDrag() {
        val mode = menu ?: return
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) mode.hide(ACTION_MODE_DRAG_HIDE_MS)
    }

    private fun selectionContentRect(): Rect {
        val bounds = grid.selectionBounds()
        return if (bounds != null) {
            val singleRow = bounds.top == bounds.bottom
            Rect(
                if (singleRow) (bounds.topCol * view.cellWidth).toInt() else 0,
                (bounds.top * view.cellHeight + view.gridOffsetY).toInt(),
                if (singleRow) {
                    ((bounds.bottomCol + 1 + grid.selectionEndExtraCols(bounds.bottom)) * view.cellWidth).toInt()
                } else {
                    view.width
                },
                ((bounds.bottom + 1) * view.cellHeight + view.gridOffsetY).toInt(),
            )
        } else {
            Rect(
                (lastPressCol * view.cellWidth).toInt(),
                (lastPressRow * view.cellHeight + view.gridOffsetY).toInt(),
                ((lastPressCol + 1) * view.cellWidth).toInt(),
                ((lastPressRow + 1) * view.cellHeight + view.gridOffsetY).toInt(),
            )
        }
    }

    private fun hitTestHandle(x: Float, y: Float): Int {
        val bounds = grid.selectionBounds() ?: return HANDLE_NONE
        val slop = HANDLE_HIT_SLOP_DP * view.resources.displayMetrics.density
        val handleHalfHeight = (handleEnd?.intrinsicHeight ?: 0) / 2f
        val startX = bounds.topCol * view.cellWidth
        val startY = (bounds.top + 1) * view.cellHeight + view.gridOffsetY + handleHalfHeight
        val endX = (bounds.bottomCol + 1 + grid.selectionEndExtraCols(bounds.bottom)) * view.cellWidth
        val endY = (bounds.bottom + 1) * view.cellHeight + view.gridOffsetY + handleHalfHeight
        val distanceToStart = hypot(x - startX, y - startY)
        val distanceToEnd = hypot(x - endX, y - endY)
        return when {
            distanceToEnd <= slop && distanceToEnd <= distanceToStart -> {
                anchorCol = bounds.topCol
                anchorRow = bounds.top
                biasRows = 1
                HANDLE_END
            }
            distanceToStart <= slop -> {
                anchorCol = bounds.bottomCol
                anchorRow = bounds.bottom
                biasRows = 1
                HANDLE_START
            }
            else -> HANDLE_NONE
        }
    }

    private fun dragSelection(x: Float, y: Float) {
        view.session?.withTerminal { handle ->
            val col = (x / view.cellWidth).toInt().coerceIn(0, grid.cols - 1)
            val row = (((y - view.gridOffsetY) / view.cellHeight).toInt() - biasRows).coerceIn(0, grid.rows - 1)
            val edgeDelta = when {
                row == 0 -> -1
                row == grid.rows - 1 -> 1
                else -> 0
            }
            if (edgeDelta != 0) {
                val before = GhosttyVt.nativeScrollbar(handle)?.get(1)
                GhosttyVt.nativeScroll(handle, edgeDelta)
                val after = GhosttyVt.nativeScrollbar(handle)?.get(1)
                if (after != null && after != before) {
                    anchorRow = (anchorRow - edgeDelta).coerceIn(0, grid.rows - 1)
                    view.noteScrollActivity()
                }
            }
            GhosttyVt.nativeSetSelection(handle, anchorCol, anchorRow, col, row)
        } ?: return
        hideMenuForDrag()
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) magnifier?.show(x, y)
        view.scheduleFrame()
    }

    fun drawHandles(canvas: Canvas) {
        if (!active) return
        val bounds = grid.selectionBounds() ?: return
        val startDrawable = handleStart
        val endDrawable = handleEnd
        if (startDrawable == null || endDrawable == null) return
        val startX = bounds.topCol * view.cellWidth
        val startTop = ((bounds.top + 1) * view.cellHeight + view.gridOffsetY).toInt()
        // Platform handle hotspots: 3/4 of the width for the left handle,
        // 1/4 for the right (frameworks/base Editor.HandleView).
        val startLeft = (startX - startDrawable.intrinsicWidth * 3 / 4f).toInt()
        startDrawable.setBounds(
            startLeft,
            startTop,
            startLeft + startDrawable.intrinsicWidth,
            startTop + startDrawable.intrinsicHeight,
        )
        startDrawable.draw(canvas)
        val endX = (bounds.bottomCol + 1 + grid.selectionEndExtraCols(bounds.bottom)) * view.cellWidth
        val endTop = ((bounds.bottom + 1) * view.cellHeight + view.gridOffsetY).toInt()
        val endLeft = (endX - endDrawable.intrinsicWidth / 4f).toInt()
        endDrawable.setBounds(
            endLeft,
            endTop,
            endLeft + endDrawable.intrinsicWidth,
            endTop + endDrawable.intrinsicHeight,
        )
        endDrawable.draw(canvas)
    }

    private fun resolveHandleDrawable(attr: Int): Drawable? {
        val value = TypedValue()
        if (!view.context.theme.resolveAttribute(attr, value, true)) return null
        if (value.resourceId == 0) return null
        return view.context.getDrawable(value.resourceId)
    }

    private companion object {
        const val HANDLE_NONE = 0
        const val HANDLE_START = 1
        const val HANDLE_END = 2
        const val HANDLE_HIT_SLOP_DP = 24f

        const val MENU_COPY = 1
        const val MENU_PASTE = 2
        const val MENU_SELECT_ALL = 3

        const val ACTION_MODE_DRAG_HIDE_MS = 300L
    }
}
