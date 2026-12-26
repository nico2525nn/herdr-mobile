package dev.herdr.mobile.feature.terminal

import android.graphics.Picture
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.herdr.mobile.core.designsystem.UiMessage
import dev.herdr.mobile.core.model.ConnectionState
import dev.herdr.mobile.core.model.InputPanelPage
import io.github.sagernet.libghostty.GhosttyTerminalView.ScrollRouting

/**
 * The terminal surface: one libghostty engine + view per attached backend, or
 * the reason there is none to show.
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
    keyboard: TerminalKeyboard,
    modifier: Modifier = Modifier,
    /** The engine has drawn the first bytes of this backend. */
    onPainted: () -> Unit = {},
    /**
     * This backend's view is going away. [capture] records its last frame;
     * call it only when a transition will use it.
     */
    onLeaving: (ownerTarget: TerminalTarget?, capture: () -> Picture?) -> Unit = { _, _ -> },
) {
    val backend = state.backend ?: return
    val backendState by backend.state.collectAsStateWithLifecycle(initialValue = BackendState.Idle)
    LaunchedEffect(backendState) { onBackendState(backendState) }
    val failure = surfaceFailure(state.connection, backendState, state.statusMessage)
    if (failure != null) {
        TerminalErrorBody(
            message = failure.message,
            onRetry = onRetry.takeIf { failure.canRetry },
            onBack = onBack,
            title = failure.title,
        )
        return
    }
    LiveTerminal(state, backend, backendState, viewModel, keyboard, onPainted, onLeaving, modifier)
}

internal data class SurfaceFailure(val title: String, val message: String, val canRetry: Boolean = true)

/**
 * What replaces the terminal, or null to show it. A failure must never render
 * as a blank terminal. While the link is down nothing replaces it: the last
 * frame stays and the link pill explains. A detach is usually transient (link
 * flap, resync); an error body there flashed on every slow link and threw away
 * the scroll position.
 */
internal fun surfaceFailure(connection: ConnectionState, backend: BackendState, message: UiMessage?): SurfaceFailure? {
    if (connection != ConnectionState.CONNECTED) return null
    if (backend is BackendState.Failed) {
        return SurfaceFailure("Can't attach", "Attach failed (${backend.code}): ${backend.message}")
    }
    // The prelude's live-screen fetch failed: the grid starts blank, possibly
    // forever on an idle pane.
    if (backend is BackendState.Attached && !backend.visibleOk) {
        return SurfaceFailure("Live screen unavailable", "The pane may be gone.", canRetry = false)
    }
    // A retry budget exhausted while the link is up.
    return when (message) {
        is UiMessage.AttachFailed -> SurfaceFailure("Can't attach", message.detail ?: "The pane did not attach.")
        is UiMessage.ReconnectTimedOut -> SurfaceFailure("Reconnect timed out", "The daemon did not answer.")
        is UiMessage.StreamChanged -> SurfaceFailure("Connection changed", "The terminal stream was replaced.")
        else -> null
    }
}

@Composable
private fun LiveTerminal(
    state: TerminalUiState,
    backend: ConnectionTerminalBackend,
    backendState: BackendState,
    viewModel: TerminalViewModel,
    keyboard: TerminalKeyboard,
    onPainted: () -> Unit,
    onLeaving: (TerminalTarget?, () -> Picture?) -> Unit,
    modifier: Modifier,
) {
    val settings = state.settings
    val scheme = remember(settings.terminalColorScheme) { state.terminalScheme() }
    var bellCount by remember { mutableIntStateOf(0) }
    val controller = rememberTerminalController(backend, settings, scheme, viewModel, onBell = { bellCount++ })
    val routing = rememberScrollRouting(backend.isRex, settings.scrollMode, state.pane)
    ScrollEffects(controller, backend.isRex, routing, settings.scrollMode, state.pane, viewModel)
    AppearanceEffects(controller, settings, scheme)
    // The switch transition keeps the old pane on screen until this one has
    // painted, and a view that never painted has nothing worth capturing when
    // it leaves.
    val painted = remember(controller) { booleanArrayOf(false) }
    FrameEffects(
        backend = backend,
        controller = controller,
        onPainted = {
            painted[0] = true
            onPainted()
        },
        requestHistory = viewModel::requestHistory,
    )
    StickyModifierEffects(controller, state.stickyModifiers, viewModel)
    TerminalKeyboardEffects(
        controller = controller,
        keyboard = keyboard,
        inputPage = state.inputPage,
        onCjkUnavailable = {
            if (settings.extraKeysEnabled) viewModel.setInputPage(InputPanelPage.EXTRA_KEYS)
        },
    )
    // User input snaps a scrolled viewport home. Collected as a flow: a
    // keystroke must not recompose the terminal.
    LaunchedEffect(viewModel.inputTick, controller) {
        viewModel.inputTick.collect { tick -> if (tick > 0) controller.scrollToBottom() }
    }
    if (settings.bellVibration || settings.hapticFeedback) {
        val haptics = LocalHapticFeedback.current
        LaunchedEffect(bellCount) {
            if (bellCount > 0) haptics.performHapticFeedback(HapticFeedbackType.LongPress)
        }
    }

    Box(modifier = modifier.fillMaxSize()) {
        // AndroidView captures `factory` on first composition; without this key
        // a tab/workspace switch (new backend → new controller) kept the OLD
        // view, still bound to the closed session, so the terminal looked dead.
        key(controller) {
            AndroidView(
                factory = { controller.view },
                modifier = Modifier.fillMaxSize(),
            )
        }
        val hostScroll = state.pane?.scroll
        if (routing == ScrollRouting.REMOTE_HOST && hostScroll != null && hostScroll.maxOffsetFromBottom > 0) {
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
