package dev.herdr.mobile.core.designsystem

import androidx.compose.animation.core.AnimationSpec
import androidx.compose.animation.core.animate
import androidx.compose.foundation.gestures.animateScrollBy
import androidx.compose.foundation.lazy.LazyListItemInfo
import androidx.compose.foundation.lazy.LazyListLayoutInfo
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.material3.ExperimentalMaterial3ExpressiveApi
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.drawscope.clipRect
import androidx.compose.ui.unit.LayoutDirection
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.launch

/**
 * One selection pill shared by every chip of a [LazyRow][androidx.compose.foundation.lazy.LazyRow]
 * rail. Selecting another chip slides the pill there instead of swapping two
 * chip fills.
 *
 * The pill is anchored to the selected item's live slot plus a start/end delta
 * that springs to zero, so a scroll moves it with the chips in the same frame
 * (no lag) while a selection change, a reorder hop or a list swap glides from
 * wherever it was last drawn. The leading edge runs on the motion scheme's fast
 * spatial spring and the trailing edge on the default one: the pill stretches
 * toward its target and settles, the M3 Expressive spatial character.
 */
@Stable
class RailIndicator internal constructor(initialKey: Any?) {
    internal var anchorKey by mutableStateOf(initialKey)

    /**
     * List index the anchor had when it was set; -1 accepts any. When layout
     * moves the anchored item to another index (a reorder), draw holds the
     * last span until the collector re-anchors, so the pill glides with the
     * chip's placement animation instead of snapping to the new slot.
     */
    internal var anchorIndex by mutableIntStateOf(-1)
    internal var startDelta by mutableFloatStateOf(0f)
    internal var endDelta by mutableFloatStateOf(0f)

    // Last drawn span in main-axis list coordinates, without the drag
    // follow (that is applied at draw time only). Written from draw, read
    // when re-anchoring; deliberately not snapshot state.
    internal var lastStart = Float.NaN
    internal var lastEnd = Float.NaN

    /** Key under the user's finger, if any; it is followed exactly. */
    internal var draggingKey: () -> Any? = { null }
}

/** A pill span along the list's main axis, in container pixels. */
internal data class IndicatorSpan(val start: Float, val end: Float) {
    val center: Float get() = (start + end) / 2f
}

/**
 * Deltas that keep a pill drawn at [drawn] visually in place once it is
 * anchored to [target]; animating them to zero moves it onto the target.
 */
internal fun reanchorDeltas(drawn: IndicatorSpan, target: IndicatorSpan): IndicatorSpan =
    IndicatorSpan(drawn.start - target.start, drawn.end - target.end)

/** True when the pill travels toward the list end, so its end edge leads. */
internal fun endEdgeLeads(drawn: IndicatorSpan, target: IndicatorSpan): Boolean =
    target.center > drawn.center

/**
 * Scroll needed to bring [item] fully into a viewport of [viewport] pixels,
 * with [margin] breathing room; 0 when it already fits.
 */
internal fun revealDelta(itemStart: Float, itemEnd: Float, viewport: Float, margin: Float): Float =
    when {
        itemEnd - itemStart + 2 * margin > viewport -> itemStart - margin
        itemStart < 0f -> itemStart - margin
        itemEnd > viewport -> itemEnd - viewport + margin
        else -> 0f
    }

private fun LazyListLayoutInfo.find(key: Any?): LazyListItemInfo? =
    if (key == null) null else visibleItemsInfo.firstOrNull { it.key == key }

private fun LazyListLayoutInfo.spanOf(info: LazyListItemInfo): IndicatorSpan {
    val start = (info.offset - viewportStartOffset).toFloat()
    return IndicatorSpan(start, start + info.size)
}

/**
 * Tracks [selectedKey] for [listState] and, when the selection changes, scrolls
 * it fully into view ([selectedIndex] is its position in the list, or -1).
 * Pair with [railIndicator] on the same list.
 */
@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
fun rememberRailIndicator(
    listState: LazyListState,
    selectedKey: Any?,
    selectedIndex: Int,
    revealMarginPx: Float = 0f,
    /**
     * The chip being dragged, if any. Its pill follows the finger exactly
     * (hops re-anchor without a glide) and reveal scrolls wait for the drop.
     */
    draggingKey: () -> Any? = { null },
): RailIndicator {
    // Anchored from the first composition: selected chips have no fill of
    // their own, so a pill that waited for the collector left the selection
    // blank for a frame on every screen entry and workspace switch.
    val indicator = remember(listState) { RailIndicator(selectedKey) }
    indicator.draggingKey = draggingKey
    val motion = MaterialTheme.motionScheme
    val leadSpec: AnimationSpec<Float> = motion.fastSpatialSpec()
    val trailSpec: AnimationSpec<Float> = motion.defaultSpatialSpec()
    val currentKey = rememberUpdatedState(selectedKey)
    val currentLead = rememberUpdatedState(leadSpec)
    val currentTrail = rememberUpdatedState(trailSpec)

    LaunchedEffect(indicator, listState) {
        snapshotFlow {
            val key = currentKey.value
            key to listState.layoutInfo.find(key)?.index
        }
            .distinctUntilChanged()
            .collectLatest { (key, index) ->
                if (key == null) {
                    indicator.anchorKey = null
                    indicator.anchorIndex = -1
                    indicator.lastStart = Float.NaN
                    indicator.lastEnd = Float.NaN
                    return@collectLatest
                }
                // Off screen: keep the old anchor. The reveal scroll brings
                // the chip in, its index appears, and the pill glides over
                // from where it was.
                if (index == null) return@collectLatest
                val layout = listState.layoutInfo
                val info = layout.find(key) ?: return@collectLatest
                val target = layout.spanOf(info)
                val drawn = IndicatorSpan(indicator.lastStart, indicator.lastEnd)
                indicator.anchorKey = key
                indicator.anchorIndex = info.index
                // A dragged chip is already under the finger: gliding from its
                // old slot threw the pill a chip's width away on every hop.
                if (drawn.start.isNaN() || drawn.end.isNaN() || indicator.draggingKey() == key) {
                    indicator.startDelta = 0f
                    indicator.endDelta = 0f
                    return@collectLatest
                }
                val delta = reanchorDeltas(drawn, target)
                indicator.startDelta = delta.start
                indicator.endDelta = delta.end
                val endLeads = endEdgeLeads(drawn, target)
                coroutineScope {
                    launch {
                        animate(
                            initialValue = delta.start,
                            targetValue = 0f,
                            animationSpec = if (endLeads) currentTrail.value else currentLead.value,
                        ) { value, _ -> indicator.startDelta = value }
                    }
                    launch {
                        animate(
                            initialValue = delta.end,
                            targetValue = 0f,
                            animationSpec = if (endLeads) currentLead.value else currentTrail.value,
                        ) { value, _ -> indicator.endDelta = value }
                    }
                }
            }
    }

    val currentIndex = rememberUpdatedState(selectedIndex)
    val currentDragging = rememberUpdatedState(draggingKey)
    LaunchedEffect(listState, selectedKey) {
        if (selectedKey == null) return@LaunchedEffect
        // Let a swapped list (another workspace's tabs) lay out first.
        withFrameNanos { }
        if (currentDragging.value() != null) return@LaunchedEffect
        val index = currentIndex.value
        if (index < 0) return@LaunchedEffect
        val layout = listState.layoutInfo
        val info = layout.find(selectedKey)
        if (info == null) {
            listState.animateScrollToItem(index)
            return@LaunchedEffect
        }
        val span = layout.spanOf(info)
        val viewport = (layout.viewportEndOffset - layout.viewportStartOffset).toFloat()
        val delta = revealDelta(span.start, span.end, viewport, revealMarginPx)
        if (delta != 0f) listState.animateScrollBy(delta, currentTrail.value)
    }
    return indicator
}

/**
 * Draws [indicator] behind the list's items as a full-height pill in [color].
 * [follow] adds a per-key main-axis offset (the reorder drag translation) so
 * the pill stays under a dragged chip. Reads layout and animation state in
 * the draw phase only: scrolling and the glide never recompose the rail.
 */
fun Modifier.railIndicator(
    indicator: RailIndicator,
    listState: LazyListState,
    color: Color,
    follow: (Any) -> Float = { 0f },
): Modifier = drawBehind {
    val key = indicator.anchorKey ?: return@drawBehind
    val layout = listState.layoutInfo
    val info = layout.find(key) ?: return@drawBehind
    val start: Float
    val end: Float
    val held = indicator.anchorIndex >= 0 && info.index != indicator.anchorIndex &&
        !indicator.lastStart.isNaN() && indicator.draggingKey() != key
    if (held) {
        // The chip changed index this frame; stay put until re-anchored.
        start = indicator.lastStart
        end = indicator.lastEnd
    } else {
        val slotStart = (info.offset - layout.viewportStartOffset).toFloat()
        start = slotStart + indicator.startDelta
        // A strong spring may cross the edges for a frame; never draw inverted.
        end = maxOf(slotStart + info.size + indicator.endDelta, start + size.height)
        indicator.lastStart = start
        indicator.lastEnd = end
    }
    val shift = follow(key)
    val drawStart = start + shift
    val drawEnd = end + shift
    val left = if (layoutDirection == LayoutDirection.Rtl) size.width - drawEnd else drawStart
    clipRect {
        drawRoundRect(
            color = color,
            topLeft = Offset(left, 0f),
            size = Size(drawEnd - drawStart, size.height),
            cornerRadius = CornerRadius(size.height / 2f),
        )
    }
}
