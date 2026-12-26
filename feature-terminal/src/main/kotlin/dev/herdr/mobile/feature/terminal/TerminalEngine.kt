package dev.herdr.mobile.feature.terminal

import android.graphics.Typeface
import android.os.Build
import android.util.Log
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.platform.LocalContext
import dev.herdr.mobile.core.model.AgentMatrix
import dev.herdr.mobile.core.model.AppSettings
import dev.herdr.mobile.core.model.Pane
import dev.herdr.mobile.core.model.ScrollMode
import dev.herdr.mobile.feature.terminal.theme.TerminalColorScheme
import io.github.sagernet.libghostty.GhosttyExtraKeysState
import io.github.sagernet.libghostty.GhosttyTerminalView
import io.github.sagernet.libghostty.GhosttyTerminalView.ScrollRouting
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch

/** One engine and view for [backend], which owns it until the view leaves. */
@Composable
internal fun rememberTerminalController(
    backend: ConnectionTerminalBackend,
    settings: AppSettings,
    scheme: TerminalColorScheme,
    viewModel: TerminalViewModel,
    onBell: () -> Unit,
): GhosttyTerminalController {
    val context = LocalContext.current
    return remember(backend) {
        GhosttyTerminalController(
            context = context,
            scrollbackLimit = settings.scrollbackLimit,
            cursorStyle = settings.cursorStyle.toGhosttyCursorStyle(),
            typeface = Typeface.create(settings.terminalFont.familyName, Typeface.NORMAL),
            fontSizeSp = settings.terminalFontSizeSp,
            scheme = scheme,
            onInput = { bytes -> viewModel.sendEngineBytes(bytes) },
            onResize = { cols, rows ->
                // Device regression hook: a production (user) build does not
                // log; the debug smoke proves the grid did not change when the
                // reconnect row appeared.
                if (Build.TYPE != "user") {
                    Log.d("HerdrGrid", "resize ${cols}x$rows")
                }
                viewModel.setAttachGrid(cols, rows)
                viewModel.resizeBackend(cols, rows)
            },
            onBell = onBell,
        )
    }
}

/**
 * How a scroll gesture reaches this pane.
 *
 * Attach replays one contiguous transcript; Herdr's reads and control
 * frames do not re-send DECSET modes (1049/1000/1002/1006), so gesture
 * routing cannot wait for the engine to discover the app's modes. It comes
 * from the pane facts the snapshot already reports.
 */
@Composable
internal fun rememberScrollRouting(isRex: Boolean, mode: ScrollMode, pane: Pane?): ScrollRouting =
    remember(isRex, mode, pane?.scroll, pane?.agent, pane?.hostScrollable) {
        // Rex streams the program's real modes: the engine itself knows
        // whether the app tracks the mouse or uses alternate scroll, so
        // scrolling is decided by modes, never by an agent table.
        if (isRex) ScrollRouting.AUTO else scrollRoutingFor(mode, pane)
    }

@Composable
internal fun ScrollEffects(
    controller: GhosttyTerminalController,
    isRex: Boolean,
    routing: ScrollRouting,
    mode: ScrollMode,
    pane: Pane?,
    viewModel: TerminalViewModel,
) {
    LaunchedEffect(controller, routing, pane?.agent, pane?.wheelRowsPerEvent) {
        controller.view.scrollRouting = routing
        controller.view.programOwnsScroll = isRex
        // Rex panes learn their wheel stride from what each gesture really
        // moved (Codex one row per notch, OpenCode three); no agent table.
        // Keyed by the program, so one pane switching agents switches stride
        // and a learned agent never calibrates again.
        controller.view.wheelStrideKey = if (isRex) {
            pane?.agent?.takeIf { it.isNotBlank() }?.let { "agent:$it" } ?: pane?.id?.let { "pane:$it" }
        } else {
            null
        }
        // Raw SGR wheel bytes are typed input. An explicit "Mouse wheel"
        // mode must not make a shell echo them; only verified wheel agents
        // or apps that enabled mouse tracking may take this path.
        controller.view.allowRawWheel = !isRex &&
            AgentMatrix.useWheelScroll(pane?.agent)
        controller.view.wheelRowsPerEvent =
            pane?.wheelRowsPerEvent?.toFloat()
                ?: AgentMatrix
                    .wheelRowsPerEvent(pane?.agent)
                    .toFloat()
    }
    LaunchedEffect(controller, mode) {
        controller.view.onRemoteScroll = { rows ->
            // An explicit Page-keys choice is the user overriding AUTO's
            // shell protection; on Core it must reach the PTY even when the
            // agent is unidentified. AUTO keeps allowPageKey=false.
            viewModel.scrollRemote(
                rows,
                allowPageKey = mode == ScrollMode.PAGE,
            )
        }
    }
}

/**
 * Theme, font and cursor follow settings live; each setter is cheap and
 * idempotent, and the engine repaints once per frame.
 */
@Composable
internal fun AppearanceEffects(controller: GhosttyTerminalController, settings: AppSettings, scheme: TerminalColorScheme) {
    LaunchedEffect(controller, scheme) { controller.applyTheme(scheme) }
    LaunchedEffect(controller, settings.terminalFont, settings.terminalFontSizeSp) {
        controller.applyFont(
            Typeface.create(settings.terminalFont.familyName, Typeface.NORMAL),
            settings.terminalFontSizeSp,
        )
    }
    LaunchedEffect(controller, settings.cursorStyle) {
        controller.applyCursorStyle(settings.cursorStyle.toGhosttyCursorStyle())
    }
}

/** Bytes → engine → frame. [onPainted] runs once the first ones are drawn. */
@Composable
internal fun FrameEffects(
    backend: ConnectionTerminalBackend,
    controller: GhosttyTerminalController,
    onPainted: () -> Unit,
    requestHistory: (ConnectionTerminalBackend, rows: Int) -> Unit,
) {
    val history = remember(backend) { RexHistoryLadder() }
    val currentOnPainted = rememberUpdatedState(onPainted)
    LaunchedEffect(backend, controller) {
        coroutineScope {
            var fed = false
            backend.frames.collect { frame ->
                when (frame) {
                    is EngineFrame.Output -> controller.feed(frame.data)
                    is EngineFrame.Grid -> {
                        controller.applyRemoteGrid(frame.cols, frame.rows)
                        return@collect
                    }
                    is EngineFrame.Snapshot -> {
                        if (!controller.replaceWithSnapshot(frame.data)) {
                            Log.w("HerdrRex", "snapshot did not decode (${frame.data.size} bytes)")
                            return@collect
                        }
                        history.received(frame.historyRows)
                    }
                }
                if (!fed) {
                    fed = true
                    // Engine output is posted to the main thread and drawn on
                    // the next vsync: one frame later the grid holds real text,
                    // so the reveal never fades in an empty terminal.
                    launch {
                        repeat(PAINT_SETTLE_FRAMES) { withFrameNanos { } }
                        currentOnPainted.value()
                    }
                }
            }
        }
    }
    // Rex: scrolling to the top of the local history asks the daemon for a
    // bigger snapshot (1k -> 4k -> 16k rows -> everything); it replaces the
    // terminal at the live position, keeping the viewport's distance from
    // the bottom.
    LaunchedEffect(controller, backend) {
        if (!backend.isRex) return@LaunchedEffect
        controller.view.onHistoryTop = {
            history.next()?.let { rows -> requestHistory(backend, rows) }
        }
    }
    // The replay cache exists for the attach race; dropping it on the very
    // first frame can discard the rest of a multi-frame prelude.
    LaunchedEffect(backend) {
        delay(2_000)
        runCatching { backend.clearReplayCache() }
    }
}

/**
 * CTRL/ALT live twice: in the app's key panel and in the engine's own latch.
 * Arming follows the panel; the engine clearing one (a chord was typed) clears
 * the panel.
 */
@Composable
internal fun StickyModifierEffects(
    controller: GhosttyTerminalController,
    armed: Set<TerminalKeyEncoder.Modifier>,
    viewModel: TerminalViewModel,
) {
    val extraKeys = remember { GhosttyExtraKeysState() }
    LaunchedEffect(controller) {
        controller.view.extraKeysState = extraKeys
        controller.view.listener = object : GhosttyTerminalView.Listener {
            override fun onFontSizeChanged(view: GhosttyTerminalView, fontSizeSp: Float) {
                viewModel.onViewFontSizeChanged(fontSizeSp.toInt())
            }
        }
    }
    val armedNow = rememberUpdatedState(armed)
    LaunchedEffect(controller) {
        fun CoroutineScope.watch(latch: StateFlow<GhosttyExtraKeysState.StickyState>, modifier: TerminalKeyEncoder.Modifier) = launch {
            var seen = false
            latch.collect { state ->
                // Skip the StateFlow's initial value: a fresh controller
                // starts INACTIVE and must not clear a panel latch that was
                // armed before the tab switch.
                if (seen && state == GhosttyExtraKeysState.StickyState.INACTIVE && modifier in armedNow.value) {
                    viewModel.clearStickyModifiers()
                }
                seen = true
            }
        }
        coroutineScope {
            watch(extraKeys.ctrl, TerminalKeyEncoder.Modifier.CTRL)
            watch(extraKeys.alt, TerminalKeyEncoder.Modifier.ALT)
        }
    }
    LaunchedEffect(controller, armed) {
        syncSticky(extraKeys.ctrl.value, TerminalKeyEncoder.Modifier.CTRL in armed) { extraKeys.toggleCtrl() }
        syncSticky(extraKeys.alt.value, TerminalKeyEncoder.Modifier.ALT in armed) { extraKeys.toggleAlt() }
    }
}

/** Force the engine latch to match the app's sticky state. */
private fun syncSticky(
    current: GhosttyExtraKeysState.StickyState,
    armed: Boolean,
    toggle: () -> Unit,
) {
    var state = current
    var attempts = 0
    while ((state != GhosttyExtraKeysState.StickyState.INACTIVE) != armed && attempts < 3) {
        toggle()
        state = when (state) {
            GhosttyExtraKeysState.StickyState.INACTIVE -> GhosttyExtraKeysState.StickyState.ARMED
            GhosttyExtraKeysState.StickyState.ARMED -> GhosttyExtraKeysState.StickyState.LOCKED
            GhosttyExtraKeysState.StickyState.LOCKED -> GhosttyExtraKeysState.StickyState.INACTIVE
        }
        attempts++
    }
}

/** Frames between the first fed bytes and a frame the engine has drawn. */
private const val PAINT_SETTLE_FRAMES = 1
