package dev.herdr.mobile.feature.terminal

import android.app.Activity
import android.graphics.Picture
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxScope
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.material3.Snackbar
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.drawscope.drawIntoCanvas
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.nativeCanvas
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.unit.dp
import androidx.core.view.WindowCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.herdr.mobile.core.designsystem.CandleGlow
import dev.herdr.mobile.core.designsystem.HerdrChromeTheme
import dev.herdr.mobile.core.designsystem.HerdrTheme
import dev.herdr.mobile.core.designsystem.UiMessage
import dev.herdr.mobile.core.designsystem.text
import dev.herdr.mobile.core.model.ConnectionState
import dev.herdr.mobile.core.model.UiFocusState
import kotlinx.coroutines.delay

/**
 * Deep-interaction screen: compact workspace/tab rails, the terminal surface, and the
 * two-page bottom input panel. The rails never grow under selection; overflow scrolls
 * horizontally.
 */
@Composable
fun TerminalScreen(
    viewModel: TerminalViewModel,
    onNavigateHome: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    // The whole screen — rails, link row, input panel, menus and dialogs —
    // wears the terminal's own colours, so the grid and its chrome are one
    // surface whatever the app theme is (see HerdrChromeTheme).
    val scheme = remember(state.settings.terminalColorScheme) { state.terminalScheme() }
    val background = Color(scheme.background.toArgb())
    val foreground = Color(scheme.foreground.toArgb())
    val appDark = HerdrTheme.dark
    HerdrChromeTheme(background = background, foreground = foreground) {
        TerminalSystemBars(chromeDark = HerdrTheme.dark, appDark = appDark)
        TerminalScreenContent(
            viewModel = viewModel,
            onNavigateHome = onNavigateHome,
            modifier = modifier.background(background),
        )
    }
}

/**
 * Status/navigation bar icons follow the terminal's lightness while this
 * screen is up (a light terminal under a dark app theme needs dark icons),
 * and go back to the app's choice when it leaves.
 */
@Composable
private fun TerminalSystemBars(chromeDark: Boolean, appDark: Boolean) {
    val view = LocalView.current
    DisposableEffect(view, chromeDark, appDark) {
        val window = (view.context as? Activity)?.window
        val controller = window?.let { WindowCompat.getInsetsController(it, view) }
        controller?.isAppearanceLightStatusBars = !chromeDark
        controller?.isAppearanceLightNavigationBars = !chromeDark
        onDispose {
            controller?.isAppearanceLightStatusBars = !appDark
            controller?.isAppearanceLightNavigationBars = !appDark
        }
    }
}

@Composable
private fun TerminalScreenContent(
    viewModel: TerminalViewModel,
    onNavigateHome: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    var backendState by remember { mutableStateOf<BackendState?>(null) }
    val keyboard = remember { TerminalKeyboard() }
    HideKeyboardWithoutPane(hasTarget = state.target != null)
    PublishFocusedPane(state)
    ReleaseInBackground(viewModel)
    val linkStatus = rememberLinkStatus(state, backendState)

    Box(modifier = modifier.fillMaxSize()) {
        Column(modifier = Modifier.fillMaxSize().windowInsetsPadding(terminalInsets())) {
            TerminalRails(state, viewModel, onNavigateHome, onSummonKeyboard = keyboard::summon)
            Box(modifier = Modifier.weight(1f).fillMaxWidth().clipToBounds()) {
                PaneArea(state, viewModel, keyboard, onNavigateHome, onBackendState = { backendState = it })
                // Link state floats over the live terminal: nothing is
                // resized, frozen or moved while the link recovers.
                TerminalLinkPill(
                    status = linkStatus,
                    modifier = Modifier
                        .align(Alignment.TopCenter)
                        .padding(top = 8.dp),
                )
                TransientMessage(state.statusMessage, onNavigateHome)
            }
            BottomInputPanel(
                viewModel = viewModel,
                state = state,
                onSendBytes = { viewModel.sendBytes(it) },
                onSendText = { viewModel.sendText(it) },
                onExtraKey = { viewModel.sendExtraKey(it) },
                onPageChange = { viewModel.setInputPage(it) },
                cjkFocus = keyboard.cjkFocus,
                onCjkFocusChanged = { keyboard.cjkFocused = it },
            )
        }
        // One light from the top of the screen through the rails and the head
        // of the terminal, behind the link pill. Separate glows per layer meet
        // at a seam.
        if (linkStatus != null) {
            val topInset = with(LocalDensity.current) { WindowInsets.safeDrawing.getTop(this).toDp() }
            CandleGlow(
                tone = linkStatus.tone,
                intensity = 0.6f,
                modifier = Modifier
                    .fillMaxWidth()
                    .height(topInset + 320.dp)
                    .align(Alignment.TopCenter),
            )
        }
    }
}

/**
 * The attached pane, or what stands in for it. Pane switches animate on a
 * shared axis: the leaving frame slides out as the arriving pane slides in
 * once it has painted.
 */
@Composable
private fun PaneArea(
    state: TerminalUiState,
    viewModel: TerminalViewModel,
    keyboard: TerminalKeyboard,
    onNavigateHome: () -> Unit,
    onBackendState: (BackendState) -> Unit,
) {
    val paneSwitch = rememberTerminalSwitch<Picture>()
    val latestState = rememberUpdatedState(state)
    LaunchedEffect(state.target == null) {
        if (state.target == null) paneSwitch.cancel()
    }
    // Opening the screen: the first pane fades in once it has painted, the
    // same way a switched-to pane arrives, instead of popping in mid-zoom.
    LaunchedEffect(Unit) {
        if (state.backend == null) paneSwitch.begin(frame = null, direction = 0)
    }
    val placeholderDue = rememberPlaceholderDue(state)
    // A failure explains itself at once: the leaving frame must not sit over
    // the error until the hold times out.
    LaunchedEffect(state.statusMessage, state.error) {
        if (state.statusMessage != null || state.error != null) paneSwitch.release()
    }
    if (state.backend != null) {
        TerminalSurface(
            state = state,
            viewModel = viewModel,
            onRetry = { viewModel.retryAttach() },
            onBack = onNavigateHome,
            onBackendState = onBackendState,
            keyboard = keyboard,
            onPainted = paneSwitch::onIncomingPainted,
            onLeaving = { ownerTarget, capture ->
                val to = latestState.value.target
                // Same pane (reattach, background release, error body) or
                // leaving the screen: no switch to animate.
                if (ownerTarget != null && to != null && ownerTarget != to) {
                    paneSwitch.begin(
                        frame = capture(),
                        direction = switchDirection(latestState.value.snapshot, ownerTarget, to),
                    )
                }
            },
            modifier = Modifier.graphicsLayer {
                alpha = paneSwitch.incomingAlpha
                translationX = paneSwitch.incomingShift * PaneSwitchSlide.toPx()
            },
        )
    } else if (placeholderDue) {
        val permanent = (state.statusMessage as? UiMessage.AttachFailed)
            ?.detail
            ?.contains("not found", ignoreCase = true) == true
        TerminalPlaceholder(
            connection = state.connection,
            hasTarget = state.target != null,
            label = state.tab?.displayLabel,
            error = state.error,
            failure = state.statusMessage,
            onRetry = if (permanent) null else ({ viewModel.retryAttach() }),
            onBack = onNavigateHome,
        )
    }
    // Otherwise a pane switch or reattach is in its short attach gap: the
    // leaving frame (or plain terminal background) covers it. A placeholder
    // there flashed "Opening …" for a frame or two on every tab switch.

    // Always composed; the frame is read in the draw phase. It is set
    // while the old view is being disposed, after this frame's
    // composition: a composed-on-demand overlay arrived a frame late
    // and the terminal flashed empty on every switch. Drawn at
    // recorded size from the top, so a keyboard that opened meanwhile
    // crops the frame instead of squashing it.
    Box(
        modifier = Modifier
            .fillMaxSize()
            .graphicsLayer {
                alpha = paneSwitch.outgoingAlpha
                translationX = paneSwitch.outgoingShift * PaneSwitchSlide.toPx()
            }
            .drawBehind {
                val frame = paneSwitch.outgoing ?: return@drawBehind
                drawIntoCanvas { it.nativeCanvas.drawPicture(frame) }
            },
    )
}

/**
 * Whether a missing backend should be explained yet. The "Opening …" line
 * waits out a normal attach; failures, a link that is not up, and "no pane"
 * show at once.
 */
@Composable
private fun rememberPlaceholderDue(state: TerminalUiState): Boolean {
    // Keyed remember, not an effect: the gap must be known in the very
    // composition that loses the backend, or that frame still flashes.
    val attachGap = state.backend == null
    var gapExpired by remember(attachGap, state.target) { mutableStateOf(!attachGap) }
    LaunchedEffect(attachGap, state.target) {
        if (attachGap) {
            delay(PLACEHOLDER_DELAY_MS)
            gapExpired = true
        }
    }
    return gapExpired ||
        state.target == null ||
        state.connection != ConnectionState.CONNECTED ||
        state.statusMessage != null ||
        state.error != null
}

@Composable
private fun BoxScope.TransientMessage(message: UiMessage?, onNavigateHome: () -> Unit) {
    // These replace the terminal (see surfaceFailure); no snackbar on top.
    val replacesTerminal = message is UiMessage.AttachFailed ||
        message is UiMessage.ReconnectTimedOut ||
        message is UiMessage.StreamChanged
    if (message == null || replacesTerminal) return
    Snackbar(
        modifier = Modifier
            .align(Alignment.BottomCenter)
            .padding(16.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(
                text = message.text(),
                modifier = Modifier.weight(1f),
            )
            if (message is UiMessage.TargetChanged) {
                TextButton(onClick = onNavigateHome) {
                    Text("Choose")
                }
            }
        }
    }
}

@Composable
private fun rememberLinkStatus(state: TerminalUiState, backendState: BackendState?): TerminalLinkStatus? {
    val busyLink = state.connection == ConnectionState.CONNECTING ||
        state.connection == ConnectionState.RECONNECTING
    val stalledSince by (state.backend?.stalledSince ?: NotStalled).collectAsStateWithLifecycle()
    // One count for one episode: a stall that turns into a reconnect keeps
    // counting from when the pane stopped answering.
    val elapsed = rememberEpisodeMillis(
        active = (busyLink || stalledSince != null) && state.backend != null,
        startedAt = stalledSince,
    )
    return terminalLinkStatus(
        connection = state.connection,
        stale = state.stale,
        failure = state.statusMessage,
        detachedReason = (backendState as? BackendState.Detached)?.reason,
        elapsedMs = elapsed,
        hasBackend = state.backend != null,
        stalled = stalledSince != null,
    )
}

/**
 * Tells the notification relay which pane is on screen. Only once it is
 * attached: a failed attach must not hide its DONE notification merely because
 * the route was chosen.
 */
@Composable
private fun PublishFocusedPane(state: TerminalUiState) {
    var attached by remember { mutableStateOf(false) }
    LaunchedEffect(state.backend) {
        val backend = state.backend
        if (backend == null) {
            attached = false
            return@LaunchedEffect
        }
        backend.state.collect { attached = it is BackendState.Attached }
    }
    DisposableEffect(state.target, attached) {
        UiFocusState.paneId = state.target?.paneId?.takeIf { attached }
        onDispose {
            if (UiFocusState.paneId == state.target?.paneId) UiFocusState.paneId = null
        }
    }
}

/**
 * App backgrounded (Home button, task switch) does NOT dispose this screen, so
 * neither DisposableEffect nor onCleared runs. Release the controller or its
 * resize lock leaks until the process dies.
 */
@Composable
private fun ReleaseInBackground(viewModel: TerminalViewModel) {
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    val focusManager = LocalFocusManager.current
    DisposableEffect(lifecycle, viewModel) {
        val observer = LifecycleEventObserver { _, event ->
            if (event == Lifecycle.Event.ON_STOP) {
                UiFocusState.terminalVisible = false
                // A focused CJK field makes the IME come back on resume, even
                // though the user dismissed it before leaving. Focus dies with
                // the backgrounded screen; the terminal keeps its own view
                // focus and no IME request is replayed.
                focusManager.clearFocus(force = true)
                viewModel.releaseForBackground()
            } else if (event == Lifecycle.Event.ON_START) {
                UiFocusState.terminalVisible = true
                viewModel.resumeAfterBackground()
            }
        }
        lifecycle.addObserver(observer)
        onDispose { lifecycle.removeObserver(observer) }
    }
}

/**
 * One inset, not two: navigationBarsPadding() + imePadding() stack when the
 * keyboard is up (the IME inset already includes the nav bar), which left a
 * dead band under the floating panel. The larger of the IME and the full
 * safe-drawing bottom also clears three-button navigation and cutouts.
 */
@Composable
private fun terminalInsets(): WindowInsets {
    val density = LocalDensity.current
    val direction = LocalLayoutDirection.current
    val safe = WindowInsets.safeDrawing
    return WindowInsets(
        left = safe.getLeft(density, direction),
        top = safe.getTop(density),
        right = safe.getRight(density, direction),
        bottom = maxOf(WindowInsets.ime.getBottom(density), safe.getBottom(density)),
    )
}

/** How long a normal attach may run before the "Opening …" line appears. */
private const val PLACEHOLDER_DELAY_MS = 600L
