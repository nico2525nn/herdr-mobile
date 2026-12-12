package dev.herdr.mobile.feature.terminal

import android.graphics.Typeface
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.isImeVisible
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.runtime.setValue
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.herdr.mobile.core.model.ConnectionState
import dev.herdr.mobile.core.model.InputPanelPage
import dev.herdr.mobile.core.model.ScrollMode
import dev.herdr.mobile.feature.terminal.theme.TerminalColorScheme
import io.github.sagernet.libghostty.GhosttyExtraKeysState
import io.github.sagernet.libghostty.GhosttyTerminalView
import io.github.sagernet.libghostty.GhosttyTerminalView.ScrollRouting
import kotlinx.coroutines.launch
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.withTimeoutOrNull

/**
 * The terminal surface: one libghostty engine + view per attached backend.
 *
 * All emulation lives in libghostty-vt (same engine Herdr itself runs): the
 * screen supplies bytes, theme/font, and the keyboard summon, and the engine
 * answers with rendering, key encoding, selection and mode-aware scrolling.
 */
@Composable
internal fun TerminalSurface(
    state: TerminalUiState,
    viewModel: TerminalViewModel,
    onRetry: () -> Unit,
    onBack: () -> Unit,
    onBackendState: (BackendState) -> Unit,
    linkRowVisible: Boolean,
    captureEpoch: Long,
    onFrameCaptured: (
        epoch: Long,
        backend: ConnectionTerminalBackend,
        target: TerminalTarget?,
        bitmap: android.graphics.Bitmap?,
    ) -> Unit,
    keyboardShowRequest: Int,
    keyboardShowHandled: Int,
    onKeyboardShowHandled: (Int) -> Unit,
    inputTick: Flow<Int>,
    cjkFocus: FocusRequester,
    cjkFieldFocused: Boolean,
    modifier: Modifier = Modifier,
    /** The engine has drawn the first bytes of this backend. */
    onPainted: () -> Unit = {},
    /**
     * This backend's view is going away. [capture] records its last frame;
     * call it only when a transition will use it.
     */
    onLeaving: (ownerTarget: TerminalTarget?, capture: () -> android.graphics.Picture?) -> Unit =
        { _, _ -> },
) {
    val backend = state.backend ?: return
    val backendState by backend.state.collectAsStateWithLifecycle(initialValue = BackendState.Idle)
    LaunchedEffect(backendState) { onBackendState(backendState) }
    // Attach failure / disconnect must never render as a blank terminal: show the
    // reason with a retry instead, and stop feeding a dead backend to the view.
    // lagged_resync is transient (daemon dropped burst frames): retry at once.
    val detached = backendState as? BackendState.Detached
    val connected = state.connection == ConnectionState.CONNECTED
    when (val bs = backendState) {
        is BackendState.Failed -> {
            // A transport failure while the link is down is not a terminal
            // failure: keep the last frame and let the link strip explain it.
            if (connected) {
                TerminalErrorBody(
                    message = "Attach failed (${bs.code}): ${bs.message}",
                    onRetry = onRetry,
                    onBack = onBack,
                )
                return
            }
        }
        // A detach is usually transient (link flap, resync). Replacing the
        // terminal with an error made a slow link flash between screen and
        // error, and threw away the user's scroll position. Keep the last
        // frame and show a reconnect overlay instead.
        is BackendState.Detached -> Unit
        // Prelude live-screen fetch failed: the grid starts BLANK (no bytes
        // yet, possibly never on an idle pane). Without this branch the user
        // stares at an empty terminal with no explanation and no recourse.
        is BackendState.Attached -> {
            if (!bs.visibleOk && connected) {
                TerminalErrorBody(
                    message = "The pane may be gone.",
                    onRetry = null,
                    onBack = onBack,
                    title = "Live screen unavailable",
                )
                return
            }
        }
        else -> {}
    }

    // A retry budget exhausted while the link is up is a content-level
    // failure: replace the terminal with the compact block. While the link is
    // down, keep the frozen frame; the strip is the status.
    if (connected) when (val message = state.statusMessage) {
        is dev.herdr.mobile.core.designsystem.UiMessage.AttachFailed -> {
            TerminalErrorBody(
                message = message.detail ?: "The pane did not attach.",
                onRetry = onRetry,
                onBack = onBack,
            )
            return
        }
        is dev.herdr.mobile.core.designsystem.UiMessage.ReconnectTimedOut -> {
            TerminalErrorBody(
                message = "The daemon did not answer.",
                onRetry = onRetry,
                onBack = onBack,
                title = "Reconnect timed out",
            )
            return
        }
        is dev.herdr.mobile.core.designsystem.UiMessage.StreamChanged -> {
            TerminalErrorBody(
                message = "The terminal stream was replaced.",
                onRetry = onRetry,
                onBack = onBack,
                title = "Connection changed",
            )
            return
        }
        else -> Unit
    }

    val settings = state.settings
    val scheme: TerminalColorScheme = remember(state.settings.terminalColorScheme) {
        state.terminalScheme()
    }
    val context = LocalContext.current
    val haptics = LocalHapticFeedback.current
    val bellEnabled = settings.bellVibration || settings.hapticFeedback
    var bellCount by remember { mutableIntStateOf(0) }

    val controller = remember(backend) {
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
                if (android.os.Build.TYPE != "user") {
                    android.util.Log.d("HerdrGrid", "resize ${cols}x$rows")
                }
                viewModel.setAttachGrid(cols, rows)
                viewModel.resizeBackend(cols, rows)
            },
            onBell = { bellCount++ },
        )
    }

    // While the status row is visible, keep the live view untouched and show
    // a frozen copy of its full frame below the row. This preserves both the
    // top and the bottom of the terminal (including a prompt at the bottom)
    // without resizing the PTY.
    LaunchedEffect(linkRowVisible, controller, captureEpoch) {
        if (!linkRowVisible) {
            onFrameCaptured(captureEpoch, backend, state.target, null)
            return@LaunchedEffect
        }
        // Bind the frame to the view that produced it, not to whatever the
        // screen's state happens to be when the 80ms callback lands.
        val ownerTarget = state.target
        val ownerBackend = backend
        delay(80)
        onFrameCaptured(
            captureEpoch,
            ownerBackend,
            ownerTarget,
            controller.view.captureFrameWithCursor(),
        )
    }

    // Attach replays one contiguous transcript; Herdr's reads and control
    // frames do not re-send DECSET modes (1049/1000/1002/1006), so gesture
    // routing cannot wait for the engine to discover the app's modes. It comes
    // from the pane facts the snapshot already reports.
    val routing = remember(
        settings.scrollMode,
        state.pane?.scroll,
        state.pane?.agent,
        state.pane?.hostScrollable,
    ) {
        // Rex streams the program's real modes: the engine itself knows
        // whether the app tracks the mouse or uses alternate scroll, so
        // scrolling is decided by modes, never by an agent table.
        if (backend.isRex) ScrollRouting.AUTO else scrollRoutingFor(settings.scrollMode, state.pane)
    }
    LaunchedEffect(controller, routing, state.pane?.agent, state.pane?.wheelRowsPerEvent) {
        controller.view.scrollRouting = routing
        controller.view.programOwnsScroll = backend.isRex
        // Rex panes learn their wheel stride from what each gesture really
        // moved (Codex one row per notch, OpenCode three); no agent table.
        // Keyed by the program, so one pane switching agents switches stride
        // and a learned agent never calibrates again.
        controller.view.wheelStrideKey = if (backend.isRex) {
            state.pane?.agent?.takeIf { it.isNotBlank() }?.let { "agent:$it" } ?: state.pane?.id?.let { "pane:$it" }
        } else {
            null
        }
        // Raw SGR wheel bytes are typed input. An explicit "Mouse wheel"
        // mode must not make a shell echo them; only verified wheel agents
        // or apps that enabled mouse tracking may take this path.
        controller.view.allowRawWheel = !backend.isRex &&
            dev.herdr.mobile.core.model.AgentMatrix.useWheelScroll(state.pane?.agent)
        controller.view.wheelRowsPerEvent =
            state.pane?.wheelRowsPerEvent?.toFloat()
                ?: dev.herdr.mobile.core.model.AgentMatrix
                    .wheelRowsPerEvent(state.pane?.agent)
                    .toFloat()
    }
    LaunchedEffect(controller, settings.scrollMode) {
        controller.view.onRemoteScroll = { rows ->
            // An explicit Page-keys choice is the user overriding AUTO's
            // shell protection; on Core it must reach the PTY even when the
            // agent is unidentified. AUTO keeps allowPageKey=false.
            viewModel.scrollRemote(
                rows,
                allowPageKey = settings.scrollMode == ScrollMode.PAGE,
            )
        }
    }

    // Theme, font and cursor follow settings live; each setter is cheap and
    // idempotent, and the engine repaints once per frame.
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

    // Bytes → engine → frame. The replay buffer exists only for the attach
    // race; once the pump is draining it, release it.
    // Fed + painted marks the first real frame: the switch transition keeps
    // the old pane on screen until then, and a view that never painted has
    // nothing worth capturing when it leaves.
    val painted = remember(controller) { booleanArrayOf(false) }
    val history = remember(backend) { RexHistoryLadder() }
    val currentOnPainted = rememberUpdatedState(onPainted)
    LaunchedEffect(backend, controller) {
        kotlinx.coroutines.coroutineScope {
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
                            android.util.Log.w("HerdrRex", "snapshot did not decode (${frame.data.size} bytes)")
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
                        painted[0] = true
                        currentOnPainted.value()
                    }
                }
            }
        }
    }
    // Rex: scrolling to the top of the local history asks the daemon for a
    // bigger snapshot (2k -> 8k -> 32k rows -> everything); it replaces the
    // terminal at the live position, keeping the viewport's distance from
    // the bottom.
    LaunchedEffect(controller, backend) {
        if (!backend.isRex) return@LaunchedEffect
        controller.view.onHistoryTop = {
            history.next()?.let { rows -> viewModel.requestHistory(backend, rows) }
        }
    }
    // The replay cache exists for the attach race; dropping it on the very
    // first frame can discard the rest of a multi-frame prelude.
    LaunchedEffect(backend) {
        delay(2_000)
        runCatching { backend.clearReplayCache() }
    }

    val extraKeys = remember { GhosttyExtraKeysState() }
    LaunchedEffect(controller) {
        controller.view.extraKeysState = extraKeys
        controller.view.listener = object : GhosttyTerminalView.Listener {
            override fun onFontSizeChanged(view: GhosttyTerminalView, fontSizeSp: Float) {
                viewModel.onViewFontSizeChanged(fontSizeSp.toInt())
            }
        }
    }
    val stickyNow = androidx.compose.runtime.rememberUpdatedState(state.stickyModifiers)
    LaunchedEffect(controller) {
        kotlinx.coroutines.coroutineScope {
            var ctrlSeen = false
            launch {
                extraKeys.ctrl.collect { latch ->
                    // Skip the StateFlow's initial value: a fresh controller
                    // starts INACTIVE and must not clear a panel latch that was
                    // armed before the tab switch.
                    if (ctrlSeen && latch == GhosttyExtraKeysState.StickyState.INACTIVE &&
                        TerminalKeyEncoder.Modifier.CTRL in stickyNow.value
                    ) {
                        viewModel.clearStickyModifiers()
                    }
                    ctrlSeen = true
                }
            }
            var altSeen = false
            launch {
                extraKeys.alt.collect { latch ->
                    if (altSeen && latch == GhosttyExtraKeysState.StickyState.INACTIVE &&
                        TerminalKeyEncoder.Modifier.ALT in stickyNow.value
                    ) {
                        viewModel.clearStickyModifiers()
                    }
                    altSeen = true
                }
            }
        }
    }
    LaunchedEffect(controller, state.stickyModifiers) {
        val ctrl = TerminalKeyEncoder.Modifier.CTRL in state.stickyModifiers
        val alt = TerminalKeyEncoder.Modifier.ALT in state.stickyModifiers
        syncSticky(extraKeys.ctrl.value, ctrl) { extraKeys.toggleCtrl() }
        syncSticky(extraKeys.alt.value, alt) { extraKeys.toggleAlt() }
    }
    // Panel page switches retarget a visible IME: the CJK draft field and the
    // terminal surface are distinct focus targets.
    @OptIn(ExperimentalLayoutApi::class)
    val imeVisible = WindowInsets.isImeVisible
    LaunchedEffect(state.inputPage, imeVisible, controller) {
        if (!imeVisible) return@LaunchedEffect
        if (state.inputPage == InputPanelPage.CJK_INPUT) {
            // The terminal View owns Android focus while it is showing. Clear
            // it before focusing the field: some IMEs (the AOSP keyboard on a
            // fresh emulator) otherwise keep the terminal's input connection.
            controller.view.clearFocus()
            cjkFocus.requestFocus()
        } else {
            controller.view.requestFocus()
        }
    }

    // One deliberate summon per request (the ledger stops re-summons on
    // recomposition after a pane switch).
    val softwareKeyboard = LocalSoftwareKeyboardController.current
    val imeVisibleNow = rememberUpdatedState(imeVisible)
    val cjkFocusedNow = rememberUpdatedState(cjkFieldFocused)
    LaunchedEffect(keyboardShowRequest, controller) {
        if (keyboardShowRequest > keyboardShowHandled) {
            onKeyboardShowHandled(keyboardShowRequest)
            if (state.inputPage == InputPanelPage.CJK_INPUT) {
                // The CJK page owns a Compose text field, not the terminal:
                // focus it and let the window show the IME. If the keyboard
                // still does not appear, fall back to the shortcut panel and
                // raise the terminal IME directly (explicit user preference).
                // requestFocus() only throws when the target is uninitialised;
                // on a slow device it can return success without the field
                // actually taking focus. Retry against the focus callback
                // instead of trusting the return value.
                var focused = false
                for (attempt in 0 until 8) {
                    if (focused) break
                    runCatching {
                        controller.view.clearFocus()
                        cjkFocus.requestFocus()
                    }
                    withFrameNanos { }
                    focused = cjkFocusedNow.value
                    if (!focused) kotlinx.coroutines.delay(50)
                }
                if (!focused) {
                    if (state.settings.extraKeysEnabled) {
                        viewModel.setInputPage(InputPanelPage.EXTRA_KEYS)
                    }
                    controller.showKeyboard()
                    return@LaunchedEffect
                }
                softwareKeyboard?.show()
                // Wait for the field's IME to appear. If it never does (some
                // IMEs ignore show() until the field is laid out), move to the
                // shortcut panel and raise the terminal IME instead. Using the
                // first visible emission (not a fixed sleep) also means a user
                // who dismisses the keyboard is not overridden.
                val appeared = withTimeoutOrNull(500) {
                    snapshotFlow { imeVisibleNow.value }.first { it }
                } != null
                if (!appeared) {
                    if (state.settings.extraKeysEnabled) {
                        viewModel.setInputPage(InputPanelPage.EXTRA_KEYS)
                    }
                    controller.showKeyboard()
                }
            } else {
                controller.showKeyboard()
            }
        }
    }

    // User input snaps a scrolled viewport home. Collected as a flow: a
    // keystroke must not recompose the terminal.
    LaunchedEffect(inputTick, controller) {
        inputTick.collect { tick -> if (tick > 0) controller.scrollToBottom() }
    }

    if (bellEnabled) {
        LaunchedEffect(bellCount) {
            if (bellCount > 0) {
                haptics.performHapticFeedback(HapticFeedbackType.LongPress)
            }
        }
    }

    // AndroidView captures `factory` on first composition; without this key a
    // tab/workspace switch (new backend → new controller) kept the OLD view,
    // still bound to the closed session, so the terminal looked dead.
    androidx.compose.foundation.layout.Box(
        modifier = modifier
            .fillMaxSize(),
    ) {
        key(controller) {
            AndroidView(
                factory = { controller.view },
                modifier = Modifier.fillMaxSize(),
            )
        }
        val hostScroll = state.pane?.scroll
        if (routing == ScrollRouting.REMOTE_HOST && hostScroll != null &&
            hostScroll.maxOffsetFromBottom > 0
        ) {
            RemoteScrollbar(
                scroll = hostScroll,
                onScrollTo = viewModel::scrollHostTo,
                modifier = Modifier
                    .align(Alignment.CenterEnd)
                    .fillMaxHeight()
                    .padding(vertical = 8.dp),
            )
        }
    }

    val ownerTarget = remember(controller) { state.target }
    val currentOnLeaving = rememberUpdatedState(onLeaving)
    DisposableEffect(controller) {
        onDispose {
            try {
                // Capture before close(): the engine still holds the screen.
                currentOnLeaving.value(ownerTarget) {
                    if (painted[0]) controller.view.captureFramePicture() else null
                }
            } finally {
                // A transition must never cost the native session and its
                // resize lock.
                controller.close()
            }
        }
    }

    TerminalDiagnostics(
        controller = controller,
        backendState = backendState,
        visible = settings.showScrollDiagnostics,
    )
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
