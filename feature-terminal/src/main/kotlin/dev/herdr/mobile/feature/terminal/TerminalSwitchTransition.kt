package dev.herdr.mobile.feature.terminal

import androidx.compose.animation.core.AnimationSpec
import androidx.compose.animation.core.animate
import androidx.compose.material3.ExperimentalMaterial3ExpressiveApi
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.unit.dp
import dev.herdr.mobile.core.model.SessionSnapshot
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/**
 * Which way terminal content travels when the visible pane changes: +1 when
 * the new pane sits later in the rails (content moves left, the new pane comes
 * in from the right), -1 when earlier, 0 when the order is unknown (fade only).
 * The outermost level that changed decides: workspace, then tab, then pane.
 */
internal fun switchDirection(
    snapshot: SessionSnapshot?,
    from: TerminalTarget,
    to: TerminalTarget,
): Int {
    snapshot ?: return 0
    fun sign(fromIndex: Int, toIndex: Int): Int =
        if (fromIndex < 0 || toIndex < 0) 0 else toIndex.compareTo(fromIndex).coerceIn(-1, 1)

    if (from.workspaceId != to.workspaceId) {
        return sign(
            snapshot.workspaces.indexOfFirst { it.id == from.workspaceId },
            snapshot.workspaces.indexOfFirst { it.id == to.workspaceId },
        )
    }
    val workspace = snapshot.workspaces.firstOrNull { it.id == to.workspaceId } ?: return 0
    if (from.tabId != to.tabId) {
        return sign(
            workspace.tabs.indexOfFirst { it.id == from.tabId },
            workspace.tabs.indexOfFirst { it.id == to.tabId },
        )
    }
    val tab = workspace.tabs.firstOrNull { it.id == to.tabId } ?: return 0
    return sign(
        tab.panes.indexOfFirst { it.id == from.paneId },
        tab.panes.indexOfFirst { it.id == to.paneId },
    )
}

/** How far terminal content travels in a pane switch (M3 shared axis: 30dp; a full-bleed terminal reads better a little further). */
internal val PaneSwitchSlide = 48.dp

/** One animated float with its own job, so a retarget never races a stale animation. */
@Stable
private class Track(initial: Float) {
    var value by mutableFloatStateOf(initial)
    private var job: Job? = null

    fun snap(to: Float) {
        job?.cancel()
        job = null
        value = to
    }

    fun animateTo(scope: CoroutineScope, target: Float, spec: AnimationSpec<Float>, then: () -> Unit = {}) {
        job?.cancel()
        val from = value
        job = scope.launch {
            animate(from, target, animationSpec = spec) { v, _ -> value = v }
            then()
        }
    }
}

/**
 * Shared-axis switch between panes, with the M3 Expressive motion scheme.
 *
 * The leaving pane's last frame is captured when its view goes away and drawn
 * on top and immediately slides out while dimming to [WAIT_ALPHA], so the tap
 * answers on the next frame and the attach gap is covered by motion. The
 * arriving pane stays invisible until its engine has painted real bytes
 * ([onIncomingPainted]); then it slides in from the other side while any rest
 * of the old frame clears. A slow attach is capped by [HOLD_TIMEOUT_MS]; the
 * screen's delayed placeholder covers anything longer.
 *
 * Shifts are in units of the slide distance: the caller multiplies by its
 * pixel distance in the graphics layer, so nothing here recomposes the
 * terminal.
 */
@Stable
internal class TerminalSwitch<F : Any> internal constructor(private val scope: CoroutineScope) {
    var outgoing by mutableStateOf<F?>(null)
        private set

    /** True while the old frame waits for the new pane's first paint. */
    var holding by mutableStateOf(false)
        private set

    private var direction by mutableIntStateOf(0)
    private val outAlpha = Track(1f)
    private val outShift = Track(0f)
    private val inAlpha = Track(1f)
    private val inShift = Track(0f)
    private var holdJob: Job? = null

    val outgoingAlpha: Float get() = outAlpha.value
    val outgoingShift: Float get() = outShift.value
    val incomingAlpha: Float get() = inAlpha.value
    val incomingShift: Float get() = inShift.value

    internal var spatial: AnimationSpec<Float>? = null
    internal var fastEffects: AnimationSpec<Float>? = null
    internal var effects: AnimationSpec<Float>? = null

    /**
     * The visible pane is about to change. [frame] is the leaving pane's last
     * frame, or null when it never painted (a rapid second switch): the frame
     * already on screen then keeps leaving.
     */
    fun begin(frame: F?, direction: Int) {
        val spatial = spatial ?: return
        holdJob?.cancel()
        if (frame != null) {
            // The leaving pane may itself still be arriving: start its frame
            // exactly where its layer was, so a quick double switch is seamless.
            outgoing = frame
            outAlpha.snap(inAlpha.value)
            outShift.snap(inShift.value)
        }
        this.direction = direction
        holding = true
        inAlpha.snap(0f)
        inShift.snap(direction.toFloat())
        if (outgoing != null) {
            // Immediate, continuous answer to the tap: the old pane leaves
            // while the new one attaches (a TUI attach measured 200-300ms on
            // a local daemon), so the wait reads as motion, not a stall.
            // It dims to a floor instead of vanishing: no empty beat before
            // the new pane arrives, and the two cross-fade when it does.
            outShift.animateTo(scope, -direction.toFloat(), spatial)
            outAlpha.animateTo(scope, minOf(outAlpha.value, WAIT_ALPHA), effects ?: spatial)
        }
        holdJob = scope.launch {
            delay(HOLD_TIMEOUT_MS)
            reveal()
        }
    }

    /** The arriving pane's engine has drawn its first real frame. */
    fun onIncomingPainted() {
        if (holding) reveal()
    }

    /**
     * The attach ended without a frame to wait for (failure, error body):
     * stop holding so the old frame does not cover the explanation.
     */
    fun release() {
        if (holding) reveal()
    }

    /** Drop any switch in flight (screen left, target cleared). */
    fun cancel() {
        holdJob?.cancel()
        holding = false
        outgoing = null
        outAlpha.snap(1f)
        outShift.snap(0f)
        inAlpha.snap(1f)
        inShift.snap(0f)
    }

    private fun reveal() {
        val spatial = spatial ?: return
        val fast = fastEffects ?: return
        val effects = effects ?: return
        holdJob?.cancel()
        holding = false
        val dir = direction
        if (outgoing != null && outAlpha.value > 0f) {
            // Whatever is left of the old frame clears quickly under the
            // arriving pane; its slide keeps running.
            outAlpha.animateTo(scope, 0f, fast) { outgoing = null }
        } else {
            // Already invisible (a switch within a frame or two of the last
            // reveal): drop it now, or it pins the old grid bitmap.
            outgoing = null
        }
        inShift.animateTo(scope, 0f, spatial)
        inAlpha.animateTo(scope, 1f, effects)
    }

    private companion object {
        const val HOLD_TIMEOUT_MS = 600L

        /** Opacity the leaving frame keeps while the new pane attaches. */
        const val WAIT_ALPHA = 0.4f
    }
}

@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
internal fun <F : Any> rememberTerminalSwitch(): TerminalSwitch<F> {
    val scope = rememberCoroutineScope()
    val switch = remember(scope) { TerminalSwitch<F>(scope) }
    val motion = MaterialTheme.motionScheme
    switch.spatial = motion.defaultSpatialSpec()
    switch.fastEffects = motion.fastEffectsSpec()
    switch.effects = motion.defaultEffectsSpec()
    return switch
}
