package dev.herdr.mobile.core.designsystem

import androidx.compose.foundation.gestures.Orientation
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.awaitLongPressOrCancellation
import androidx.compose.foundation.gestures.scrollBy
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.hapticfeedback.HapticFeedback
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.nestedscroll.NestedScrollConnection
import androidx.compose.ui.input.nestedscroll.NestedScrollSource
import androidx.compose.ui.input.pointer.AwaitPointerEventScope
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.PointerId
import androidx.compose.ui.input.pointer.changedToUpIgnoreConsumed
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.zIndex
import kotlin.math.abs
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/**
 * Long-press-drag reorder for lazy lists, orientation-agnostic (LazyColumn and
 * LazyRow share [LazyListState] 1-D layout info, so the same math serves both).
 *
 * The drag reorders LOCALLY (visual only, animated by the caller's
 * `Modifier.animateItem()`); on drop a single [onDrop] fires and the server
 * confirms via refetch. No optimistic patching: concurrent remote moves win on
 * the next snapshot. Snapshot updates mid-drag (status flicker) never teleport
 * the list — resync waits for idle.
 *
 * Entry is long-press (never plain drag) so scrolling is untouched. Edge
 * auto-scroll runs while the pointer sits in the outer 120px.
 */
@Composable
fun <T> rememberReorderState(
    items: List<T>,
    key: (T) -> Any,
    onDrop: (item: T, toIndex: Int) -> Unit,
    /**
     * Fires when a press ends without moving past slop (a plain long-press).
     * Rails use it to open the long-press menu on UP instead of on press:
     * opening on press steals the gesture stream into the popup and makes
     * drag-takeover impossible.
     */
    onLongPressWithoutMove: ((item: T) -> Unit)? = null,
): ReorderState<T> {
    val listState = rememberLazyListState()
    val haptics = LocalHapticFeedback.current
    val scope = rememberCoroutineScope()
    // Stable identity (NO key): keying it would orphan the UI on the old
    // object after every resync — the list would freeze on stale order.
    val state = remember { ReorderState(items, key, listState, haptics, scope) }
    // Remembered once, so it must not keep the first composition's callbacks.
    SideEffect {
        state.onDrop = onDrop
        state.onLongPressWithoutMove = onLongPressWithoutMove
    }
    LaunchedEffect(items) { state.sync(items) }
    LaunchedEffect(state.draggingKey) {
        if (state.draggingKey != null) state.autoScroll()
    }
    return state
}

/** Live reorder state. What it exposes is observable. */
class ReorderState<T> internal constructor(
    items: List<T>,
    private val key: (T) -> Any,
    val listState: LazyListState,
    private val haptics: HapticFeedback,
    private val scope: CoroutineScope,
) {
    internal var onDrop: (T, Int) -> Unit = { _, _ -> }
    internal var onLongPressWithoutMove: ((T) -> Unit)? = null

    /** The order to show: the caller's, plus the drag in progress. */
    var order by mutableStateOf(items)
        private set
    var draggingKey by mutableStateOf<Any?>(null)
        private set

    /** The newest list from the caller, kept even mid-drag. */
    private var latest = items

    /**
     * A server rejection that landed mid-drag. Applying it then would fight
     * the finger, so it waits for the drag to end.
     */
    private var pendingReset: List<T>? = null

    /**
     * Last arming or motion. [sync] must not trust the gesture lifecycle
     * alone: if its end never ran (UP stolen by a nested clickable), a stuck
     * arm would freeze the list forever.
     */
    private var lastDragAt = 0L
    private var idsAtStart = emptyList<Any>()
    private var scrollDirection = 0
    private var vertical by mutableStateOf(true)
    private var dragOffsetPx by mutableFloatStateOf(0f)

    // Slot geometry captured once at arm time. Hop detection and the follow
    // offset derive from these + finger travel only — never from the live
    // layout offset, which shifts on every hop and would cascade.
    private var anchorOffsetPx by mutableFloatStateOf(0f)
    private var anchorSizePx by mutableFloatStateOf(0f)
    private var anchorViewportPx by mutableFloatStateOf(0f)

    /**
     * Attach to the lazy container via `Modifier.nestedScroll`. While a drag
     * is armed it swallows pre-scroll so the parent never sees (or consumes)
     * the moves. No recomposition on arm, so it can't cancel the very gesture
     * it protects (unlike flipping `userScrollEnabled`, which reconfigures the
     * row mid-gesture and kills working drags — observed).
     */
    val scrollBlocker: NestedScrollConnection = object : NestedScrollConnection {
        override fun onPreScroll(available: Offset, source: NestedScrollSource): Offset =
            if (draggingKey != null) available else Offset.Zero
    }

    /** True while [item] is the dragged one. */
    fun isDragging(item: T, key: (T) -> Any): Boolean = draggingKey == key(item)

    /** Restores the server list after a rejected move; mid-drag, on release. */
    fun resetTo(next: List<T>) {
        if (draggingKey == null) order = next else pendingReset = next
    }

    internal fun sync(items: List<T>) {
        latest = items
        if (draggingKey != null && System.currentTimeMillis() - lastDragAt > STUCK_ARM_MS) {
            draggingKey = null
            scrollDirection = 0
        }
        if (draggingKey == null) {
            order = items
            pendingReset = null
        } else if (pendingReset != null) {
            // A rollback is pending: apply the newest list at the drag's end
            // rather than the one captured at rejection time.
            pendingReset = items
        }
    }

    /** Scrolls while the finger rests near an edge, until the drag ends. */
    internal suspend fun autoScroll() {
        while (draggingKey != null) {
            if (scrollDirection != 0) listState.scrollBy(scrollDirection * 18f)
            delay(16)
        }
    }

    /**
     * Gesture modifier for the item's drag handle (or whole item).
     *
     * Not detectDragGesturesAfterLongPress: the stock helper cancels when
     * moves arrive consumed in the Main pass, which scrollable parents do to
     * rail drags (observed: arm then instant cancel, zero motion). This reads
     * RAW deltas and claims leftovers itself; [scrollBlocker] starves the
     * parent scroll so nothing double-moves.
     */
    fun handleModifier(item: T): Modifier {
        val itemKey = key(item)
        return Modifier.pointerInput(itemKey) {
            try {
                awaitEachGesture {
                    val down = awaitFirstDown(requireUnconsumed = false)
                    // Waits the long-press timeout itself; null on early
                    // move/UP (plain tap/scroll — not ours).
                    if (awaitLongPressOrCancellation(down.id) == null) return@awaitEachGesture
                    arm(itemKey)
                    when (trackDrag(down.id, itemKey)) {
                        DragEnd.CANCELLED -> cancel()
                        DragEnd.MOVED -> drop(item, itemKey)
                        DragEnd.IN_PLACE -> releaseInPlace(item)
                    }
                }
            } finally {
                // The row itself can be removed mid-gesture; release the drag
                // so auto-scroll and [sync] recover. A completed drag already
                // cleared the key; its optimistic order stays.
                if (draggingKey == itemKey) cancel()
            }
        }
    }

    private enum class DragEnd { CANCELLED, MOVED, IN_PLACE }

    private fun arm(itemKey: Any) {
        val layout = listState.layoutInfo
        lastDragAt = System.currentTimeMillis()
        vertical = layout.orientation == Orientation.Vertical
        draggingKey = itemKey
        idsAtStart = order.map(key)
        dragOffsetPx = 0f
        // Zeros if the item isn't laid out: the target math degrades to raw
        // travel, still monotonic.
        val anchor = layout.visibleItemsInfo.firstOrNull { it.key == itemKey }
        anchorOffsetPx = anchor?.offset?.toFloat() ?: 0f
        anchorSizePx = anchor?.size?.toFloat() ?: 0f
        anchorViewportPx = layout.viewportStartOffset.toFloat()
        scrollDirection = 0
        haptics.performHapticFeedback(HapticFeedbackType.LongPress)
    }

    private suspend fun AwaitPointerEventScope.trackDrag(pointer: PointerId, itemKey: Any): DragEnd {
        var travel = 0f
        var moved = false
        while (true) {
            val event = awaitPointerEvent(PointerEventPass.Initial)
            // No change: the pointer/node disappeared without an UP. Consumed:
            // Compose's cancel synthesis (pressed=false). Commit neither.
            val change = event.changes.firstOrNull { it.id == pointer }
            if (change == null || change.isConsumed) return DragEnd.CANCELLED
            if (change.changedToUpIgnoreConsumed()) return if (moved) DragEnd.MOVED else DragEnd.IN_PLACE
            val delta = change.position - change.previousPosition
            val main = if (vertical) delta.y else delta.x
            if (!moved) {
                travel += main
                if (abs(travel) < viewConfiguration.touchSlop) continue
                moved = true
            }
            change.consume()
            dragBy(main, itemKey)
        }
    }

    private fun dragBy(main: Float, itemKey: Any) {
        dragOffsetPx += main
        lastDragAt = System.currentTimeMillis()
        val center = fingerCenter()
        val from = order.indexOfFirst { key(it) == itemKey }
        val to = hopTarget(center, from, itemKey)
        if (to != null) {
            order = order.toMutableList().apply { add(to, removeAt(from)) }
            haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
        }
        val layout = listState.layoutInfo
        scrollDirection = when {
            center - layout.viewportStartOffset < EDGE_PX -> -1
            center > layout.viewportEndOffset - EDGE_PX -> 1
            else -> 0
        }
    }

    /**
     * The finger in list coordinates: the frozen anchor plus its travel,
     * corrected for list scroll since arming (auto-scroll shifts every layout
     * offset under us).
     */
    private fun fingerCenter(): Float = anchorOffsetPx + dragOffsetPx + anchorSizePx / 2f +
        (listState.layoutInfo.viewportStartOffset - anchorViewportPx)

    /**
     * The neighbour's index once [center] crossed the midpoint between the two
     * slots. Long jumps resolve one hop per move event — no teleporting, no
     * cascade.
     */
    private fun hopTarget(center: Float, from: Int, itemKey: Any): Int? {
        val layout = listState.layoutInfo
        val self = layout.visibleItemsInfo.firstOrNull { it.key == itemKey } ?: return null
        if (from < 0) return null
        val forward = dragOffsetPx >= 0
        val to = if (forward) from + 1 else from - 1
        val neighbor = order.getOrNull(to) ?: return null
        val slot = layout.visibleItemsInfo.firstOrNull { it.key == key(neighbor) }
        val boundary = when {
            // Scrolled out of view: hop at the viewport edge toward it.
            slot == null -> (if (forward) layout.viewportEndOffset else layout.viewportStartOffset).toFloat()
            forward -> (self.offset + self.size + slot.offset) / 2f
            else -> (slot.offset + slot.size + self.offset) / 2f
        }
        return to.takeIf { if (forward) center >= boundary else center <= boundary }
    }

    private fun disarm() {
        draggingKey = null
        scrollDirection = 0
        dragOffsetPx = 0f
    }

    /** Shows the server's order: a pending rejection, else the newest list. */
    private fun adoptServerOrder() {
        order = pendingReset ?: latest
        pendingReset = null
    }

    private fun cancel() {
        disarm()
        adoptServerOrder()
    }

    private fun drop(item: T, itemKey: Any) {
        val to = order.indexOfFirst { key(it) == itemKey }
        disarm()
        // A rejection arrived mid-drag (another move derived from the rejected
        // order would compound the error), or another client changed the list
        // (the row index is meaningless): the server's order wins.
        if (pendingReset != null || latest.map(key) != idsAtStart) {
            adoptServerOrder()
        } else if (to >= 0) {
            onDrop(item, to)
        }
    }

    private fun releaseInPlace(item: T) {
        cancel()
        if (onLongPressWithoutMove == null) return
        // Deferred past the gesture: opening a menu synchronously inside
        // UP-handling lets the in-flight UP interact with the newborn UI
        // (instant dismiss or phantom clicks).
        scope.launch {
            delay(50)
            onLongPressWithoutMove?.invoke(item)
        }
    }

    /**
     * Main-axis translation that keeps the dragged item under the finger, or 0
     * when [itemKey] is not being dragged. Reads snapshot state: call it from
     * a draw/layer block so only that phase re-runs. A selection indicator
     * drawn behind the list adds the same value so it travels with the chip.
     */
    fun dragFollowPx(itemKey: Any): Float {
        if (draggingKey != itemKey) return 0f
        val info = listState.layoutInfo.visibleItemsInfo
            .firstOrNull { it.key == itemKey }
        // Minus the live slot center. Live layout is safe here (rendering only
        // — hop logic never reads it) and keeps the glide smooth during settle
        // animations.
        val slotCenter = if (info != null) {
            info.offset + info.size / 2f
        } else {
            anchorOffsetPx + anchorSizePx / 2f
        }
        return fingerCenter() - slotCenter
    }

    fun draggedModifier(item: T, key: (T) -> Any): Modifier {
        if (!isDragging(item, key)) return Modifier
        val itemKey = key(item)
        return Modifier
            .graphicsLayer {
                val follow = dragFollowPx(itemKey)
                if (vertical) translationY = follow else translationX = follow
                scaleX = 1.02f
                scaleY = 1.02f
            }
            .zIndex(1f)
    }

    private companion object {
        const val STUCK_ARM_MS = 2_000L

        /** Auto-scroll runs while the finger is this close to an edge. */
        const val EDGE_PX = 120
    }
}
