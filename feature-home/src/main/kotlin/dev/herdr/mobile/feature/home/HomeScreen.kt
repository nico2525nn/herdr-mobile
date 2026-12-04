package dev.herdr.mobile.feature.home

import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import androidx.compose.material3.FloatingActionButton
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Snackbar
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.positionInWindow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.herdr.mobile.core.designsystem.LocalUiCopy
import dev.herdr.mobile.core.model.ConnectionState
import kotlinx.coroutines.delay

/**
 * Semantic overview: workspace cards with peer tab chips, never a terminal grid.
 *
 * - Tapping a card body opens the workspace's last active tab in Terminal.
 * - Tapping a tab chip opens exactly that tab.
 * - No chip is ever rendered selected: on Home every tab is a peer and the only
 *   differentiator is the status dot.
 */
@Composable
fun HomeScreen(
    viewModel: HomeViewModel,
    onOpenWorkspace: (workspaceId: String, tabId: String?) -> Unit,
    onOpenTab: (workspaceId: String, tabId: String) -> Unit,
    modifier: Modifier = Modifier,
) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val message by viewModel.message.collectAsStateWithLifecycle()
    val updateRunning by viewModel.updateRunning.collectAsStateWithLifecycle()
    // Command errors are transient feedback, not a permanent banner: clear
    // them after a few seconds (or when the next command succeeds).
    LaunchedEffect(message) {
        if (message != null) {
            delay(5_000)
            viewModel.clearMessage()
        }
    }
    var tabMenu by remember { mutableStateOf<HomeTabMenuTarget?>(null) }
    var wsMenu by remember { mutableStateOf<HomeWsMenuTarget?>(null) }
    var showCreate by rememberSaveable { mutableStateOf(false) }
    var showConnectionDetail by remember { mutableStateOf(false) }
    // Screen origin in window coords: menu anchors render here, so press
    // points (window coords) are offset back by this to land on the chip.
    var screenOrigin by remember { mutableStateOf(Offset.Zero) }

    Box(modifier = modifier.fillMaxSize()) {
        Column(
            modifier = Modifier
                .fillMaxSize()
                .onGloballyPositioned { screenOrigin = it.positionInWindow() },
        ) {
            HomeHeader(
                workspaceCount = state.workspaceCount,
                tabCount = state.tabCount,
                connection = state.connection,
                stale = state.stale,
                error = state.error,
                onStatusClick = if (
                    state.error != null &&
                    (state.connection == ConnectionState.FAILED ||
                        state.connection == ConnectionState.CONNECTING)
                ) {
                    { showConnectionDetail = true }
                } else {
                    null
                },
            )
            state.updateAvailable?.let { latest ->
                HerdrUpdatePill(
                    latest = latest,
                    running = updateRunning,
                    onUpdate = { viewModel.runHerdrUpdate() },
                )
            }
            HomeBody(
                state = state,
                viewModel = viewModel,
                onOpenWorkspace = onOpenWorkspace,
                onOpenTab = onOpenTab,
                screenOrigin = screenOrigin,
                onTabMenu = { tabMenu = it },
                onWsMenu = { wsMenu = it },
            )
        }

        // New workspace. Always available — while offline the create call
        // fails with a surfaced message instead of a dead button.
        FloatingActionButton(
            onClick = { showCreate = true },
            modifier = Modifier
                .align(Alignment.BottomEnd)
                .padding(16.dp),
            containerColor = MaterialTheme.colorScheme.primaryContainer,
            contentColor = MaterialTheme.colorScheme.onPrimaryContainer,
        ) {
            Icon(Icons.Filled.Add, contentDescription = "New workspace")
        }
        message?.let { shown ->
            Snackbar(
                modifier = Modifier
                    .align(Alignment.BottomCenter)
                    .padding(16.dp),
            ) {
                Text(LocalUiCopy.current.render(shown))
            }
        }
    }

    HomeMenusAndDialogs(
        viewModel = viewModel,
        tabMenu = tabMenu,
        onTabMenuChange = { tabMenu = it },
        wsMenu = wsMenu,
        onWsMenuChange = { wsMenu = it },
        showCreate = showCreate,
        onShowCreateChange = { showCreate = it },
        connectionDetail = if (showConnectionDetail) state.error else null,
        showConnectionDetail = showConnectionDetail,
        onDismissConnectionDetail = { showConnectionDetail = false },
    )
}

/** The one region under the header: skeleton, offline, empty or the list. */
@Composable
private fun HomeBody(
    state: HomeUiState,
    viewModel: HomeViewModel,
    onOpenWorkspace: (workspaceId: String, tabId: String?) -> Unit,
    onOpenTab: (workspaceId: String, tabId: String) -> Unit,
    screenOrigin: Offset,
    onTabMenu: (HomeTabMenuTarget) -> Unit,
    onWsMenu: (HomeWsMenuTarget) -> Unit,
) {
    val firstLoad = state.snapshot == null && state.error == null &&
        (state.connection == ConnectionState.CONNECTING ||
            state.connection == ConnectionState.RECONNECTING ||
            state.connection == ConnectionState.IDLE)
    when {
        firstLoad -> HomeSkeleton(modifier = Modifier.fillMaxSize())

        state.snapshot == null && state.showOfflineBanner -> HomeOfflineBody(
            error = state.error,
            onRetry = { viewModel.retry() },
            modifier = Modifier.fillMaxSize(),
        )

        state.snapshot == null -> HomeEmptyBody(modifier = Modifier.fillMaxSize())

        else -> {
            // A snapshot kept through a dead or re-dialing link is last known
            // state, not live state: step it back so the dots are not read as
            // current. Nothing moves; only emphasis changes.
            val linkDown = state.connection == ConnectionState.RECONNECTING ||
                state.connection == ConnectionState.FAILED ||
                (state.connection == ConnectionState.CONNECTING && state.error != null)
            val listAlpha by animateFloatAsState(
                targetValue = if (linkDown) 0.55f else 1f,
                animationSpec = MaterialTheme.motionScheme.defaultEffectsSpec(),
                label = "home-stale-alpha",
            )
            // Width-adaptive: phones keep the reorderable single column;
            // tablets tile the same cards (2 cols ≥600dp, 3 cols ≥840dp).
            BoxWithConstraints(
                modifier = Modifier
                    .fillMaxSize()
                    .graphicsLayer { alpha = listAlpha },
            ) {
                val columns = when {
                    maxWidth < 600.dp -> 1
                    maxWidth < 840.dp -> 2
                    else -> 3
                }
                if (columns == 1) {
                    WorkspaceList(
                        state = state,
                        onMoveWorkspace = viewModel::moveWorkspace,
                        onOpenWorkspace = onOpenWorkspace,
                        onOpenTab = onOpenTab,
                        screenOrigin = screenOrigin,
                        onTabMenu = onTabMenu,
                        onWsMenu = onWsMenu,
                        resetKey = state.reorderReset,
                    )
                } else {
                    WorkspaceGrid(
                        state = state,
                        columns = columns,
                        onOpenWorkspace = onOpenWorkspace,
                        onOpenTab = onOpenTab,
                        screenOrigin = screenOrigin,
                        onTabMenu = onTabMenu,
                        onWsMenu = onWsMenu,
                    )
                }
            }
        }
    }
}
