package dev.herdr.mobile.core.designsystem

import androidx.compose.animation.core.AnimationSpec
import androidx.compose.animation.core.animate
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.ExperimentalMaterial3ExpressiveApi
import androidx.compose.material3.MaterialTheme
import androidx.compose.foundation.text.BasicText
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.TransformOrigin
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.lerp
import androidx.compose.ui.layout.layout
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.positionInWindow
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.dp
import androidx.compose.ui.util.lerp
import dev.herdr.mobile.core.model.AgentStatus
import kotlin.math.roundToInt

/** Where a flying chip starts: the tapped Home chip, in window coordinates. */
@Immutable
data class ChipFlightSource(
    val key: Any,
    val bounds: Rect,
    val label: String,
    val status: AgentStatus,
    val fill: Color,
    val content: Color,
    val launchedAtMs: Long,
)

/** Where it lands: the selected rail chip and the pill colours it becomes. */
@Immutable
data class ChipFlightTarget(
    val bounds: Rect,
    val fill: Color,
    val content: Color,
)

/**
 * Home -> Terminal container transform for one chip, without a
 * SharedTransitionLayout. Measured on the API 37 emulator, wrapping the
 * NavHost in a SharedTransitionLayout doubled the UI-thread draw of the open
 * frame (~170ms -> ~340ms); this flies a single overlay chip instead.
 *
 * Home calls [launch] with the tapped chip before navigating; the terminal's
 * selected rail chip reports itself through [land]; [ChipFlightOverlay], drawn
 * above the NavHost so the screens' fades do not touch it, moves a copy of the
 * chip from one rect to the other while both real chips hide ([isFlying]).
 * Main thread only.
 */
@Stable
class ChipFlights(private val clockMs: () -> Long = { android.os.SystemClock.uptimeMillis() }) {
    // State, not a plain field: the terminal's first frame must already
    // hide its landing spot, before the flight is claimed in layout.
    private var pending by mutableStateOf<ChipFlightSource?>(null)

    var source by mutableStateOf<ChipFlightSource?>(null)
        private set
    var target by mutableStateOf<ChipFlightTarget?>(null)
        private set
    internal var progress by mutableFloatStateOf(0f)

    /**
     * Home: this chip was tapped and its screen is about to open. The launch
     * time is stamped here, on this instance's clock, so expiry and tests
     * share one clock.
     */
    fun launch(source: ChipFlightSource) {
        pending = source.copy(launchedAtMs = clockMs())
    }

    /** Stops a flight in the air (Home came back before it landed). */
    fun abort() {
        if (source != null) finish()
    }

    /**
     * Terminal: the selected rail chip for [key] is at [bounds]. The first
     * report for a fresh launch starts the flight; later reports (a reveal
     * scroll, a font change) retarget it.
     */
    fun land(key: Any, bounds: Rect, fill: Color, content: Color) {
        val flying = source
        val next = pending
        if (flying != null && (next == null || next.key != key)) {
            if (flying.key == key) target = ChipFlightTarget(bounds, fill, content)
            return
        }
        // A newer launch for this landing spot supersedes a flight still in
        // the air (back and another tap within one spring): it was never
        // claimed before, so its chip and the rail pill stayed hidden until
        // the launch expired.
        if (flying != null) finish()
        val launched = pending ?: return
        pending = null
        if (launched.key != key || clockMs() - launched.launchedAtMs > MAX_AGE_MS) return
        progress = 0f
        target = ChipFlightTarget(bounds, fill, content)
        source = launched
    }

    /** True while [key]'s copy is in the air (Home hides its chip). */
    fun isFlying(key: Any): Boolean = source?.key == key

    /**
     * True while [key]'s landing spot must stay empty: the flight is in the
     * air, or launched and about to be claimed by the first terminal layout.
     */
    fun isInbound(key: Any): Boolean =
        source?.key == key || pending?.takeIf { clockMs() - it.launchedAtMs <= MAX_AGE_MS }?.key == key

    /** True while any chip is inbound (the rail pill waits for it). */
    val anyInbound: Boolean get() = source != null || pending != null

    /** The launch that has not landed yet, for the expiry effect. */
    internal val pendingLaunch: ChipFlightSource? get() = pending

    /** Drops [launch] if it is still unclaimed (no terminal chip took it). */
    internal fun expire(launch: ChipFlightSource) {
        if (pending === launch) pending = null
    }

    internal fun finish() {
        source = null
        target = null
        progress = 0f
    }

    companion object {
        /** A launch older than this (navigation failed or retargeted) is dropped. */
        const val MAX_AGE_MS = 1_500L
    }
}

val LocalChipFlights = staticCompositionLocalOf<ChipFlights?> { null }

/** Flight keys shared by Home and the Terminal rails. */
object ChipFlightKeys {
    fun tab(tabId: String): Any = "flight:tab:$tabId"
}

/** Linear interpolation between two rects (corners move independently). */
internal fun lerpRect(from: Rect, to: Rect, fraction: Float): Rect = Rect(
    left = lerp(from.left, to.left, fraction),
    top = lerp(from.top, to.top, fraction),
    right = lerp(from.right, to.right, fraction),
    bottom = lerp(from.bottom, to.bottom, fraction),
)

/**
 * Draws the flying chip. Place it above the NavHost, filling the window
 * area the screens use. Position and size are applied in layout/draw only;
 * the copy recomposes once per flight, not per frame.
 */
@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
fun ChipFlightOverlay(flights: ChipFlights, modifier: Modifier = Modifier) {
    // An unclaimed launch (navigation failed, the tab was not selected or
    // not on screen) must not keep the rail pill hidden.
    val pendingLaunch = flights.pendingLaunch
    LaunchedEffect(pendingLaunch) {
        if (pendingLaunch != null) {
            kotlinx.coroutines.delay(ChipFlights.MAX_AGE_MS)
            flights.expire(pendingLaunch)
        }
    }
    val source = flights.source ?: return
    val spec: AnimationSpec<Float> = MaterialTheme.motionScheme.defaultSpatialSpec()
    val currentSpec = rememberUpdatedState(spec)
    LaunchedEffect(source) {
        animate(0f, 1f, animationSpec = currentSpec.value) { value, _ -> flights.progress = value }
        flights.finish()
    }
    var origin by remember { mutableStateOf(Offset.Zero) }
    // The tapped chip is in its pressed shape (8dp) when the flight starts.
    val restCorner = with(androidx.compose.ui.platform.LocalDensity.current) { 8.dp.toPx() }
    Box(
        modifier = modifier
            .fillMaxSize()
            .onGloballyPositioned { origin = it.positionInWindow() }
            .clearAndSetSemantics { },
    ) {
        Row(
            modifier = Modifier
                // Laid out once at the source size; the flight is a layer
                // transform, so text never re-wraps mid-air.
                .layout { measurable, constraints ->
                    val w = source.bounds.width.roundToInt().coerceAtLeast(1)
                    val h = source.bounds.height.roundToInt().coerceAtLeast(1)
                    val placeable = measurable.measure(Constraints.fixed(w, h))
                    layout(constraints.maxWidth, constraints.maxHeight) { placeable.place(0, 0) }
                }
                .graphicsLayer {
                    val to = flights.target?.bounds ?: source.bounds
                    val p = flights.progress
                    val rect = lerpRect(source.bounds, to, p)
                    transformOrigin = TransformOrigin(0f, 0f)
                    translationX = rect.left - origin.x
                    translationY = rect.top - origin.y
                    scaleX = rect.width / source.bounds.width.coerceAtLeast(1f)
                    scaleY = rect.height / source.bounds.height.coerceAtLeast(1f)
                }
                .drawBehind {
                    val to = flights.target
                    val p = flights.progress.coerceIn(0f, 1f)
                    val fill = if (to != null) lerp(source.fill, to.fill, p) else source.fill
                    // Rest corner (12dp) opens up into the selection pill.
                    val radius = lerp(restCorner, size.height / 2f, p)
                    drawRoundRect(color = fill, cornerRadius = CornerRadius(radius))
                }
                .padding(start = 10.dp, end = 12.dp, top = 6.dp, bottom = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            StatusDot(status = source.status, diameter = 10.dp, describe = false)
            // Colour is produced at draw time from the flight's progress: no
            // recomposition per frame, even while a reveal scroll retargets.
            BasicText(
                text = source.label,
                style = MaterialTheme.typography.labelLarge,
                color = {
                    val to = flights.target?.content ?: source.content
                    lerp(source.content, to, flights.progress.coerceIn(0f, 1f))
                },
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
    }
}
