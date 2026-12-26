package dev.herdr.mobile.feature.home

import androidx.compose.animation.animateContentSize
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.PressInteraction
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.DragHandle
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.layout.boundsInWindow
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.positionInWindow
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.toSize
import androidx.compose.ui.unit.dp
import dev.herdr.mobile.core.designsystem.HerdrMonoSmall
import dev.herdr.mobile.core.designsystem.HerdrPageGutter
import dev.herdr.mobile.core.designsystem.ChipFlightKeys
import dev.herdr.mobile.core.designsystem.ChipFlightSource
import dev.herdr.mobile.core.designsystem.LocalChipFlights
import dev.herdr.mobile.core.designsystem.PeerTabChip
import dev.herdr.mobile.core.designsystem.StatusDot
import dev.herdr.mobile.core.designsystem.contentDescription
import dev.herdr.mobile.core.designsystem.rememberReorderState
import dev.herdr.mobile.core.model.Tab
import dev.herdr.mobile.core.model.Workspace

/** Room under the last card for the FAB. */
private val ListPadding = PaddingValues(
    start = HerdrPageGutter,
    top = 8.dp,
    end = HerdrPageGutter,
    bottom = 96.dp,
)

/** Window point → offset of the screen-level menu anchor. */
private fun Offset.anchorFrom(screenOrigin: Offset) = IntOffset(
    (x - screenOrigin.x).toInt(),
    (y - screenOrigin.y).toInt(),
)

/**
 * The phone list with drag-reorder (handle in each card header). Local-visual
 * drag, single server move on drop — see [rememberReorderState]. Everything
 * arrives as state plus callbacks, so instrumented tests can render a fixed
 * snapshot without a view model.
 */
@Composable
internal fun WorkspaceList(
    state: HomeUiState,
    onMoveWorkspace: (workspaceId: String, toIndex: Int) -> Unit,
    onOpenWorkspace: (workspaceId: String, tabId: String?) -> Unit,
    onOpenTab: (workspaceId: String, tabId: String) -> Unit,
    screenOrigin: Offset,
    onTabMenu: (HomeTabMenuTarget) -> Unit,
    onWsMenu: (HomeWsMenuTarget) -> Unit,
    modifier: Modifier = Modifier,
    resetKey: Long = 0,
) {
    val snapshot = state.snapshot ?: return
    val reorder = rememberReorderState(
        items = snapshot.workspaces,
        key = { it.id },
        onDrop = { ws, to -> onMoveWorkspace(ws.id, to) },
    )
    LaunchedEffect(resetKey) {
        reorder.resetTo(snapshot.workspaces)
    }
    LazyColumn(
        state = reorder.listState,
        modifier = modifier
            .fillMaxSize()
            .nestedScroll(reorder.scrollBlocker),
        contentPadding = ListPadding,
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        items(items = reorder.order, key = { it.id }) { workspace ->
            Box(modifier = Modifier.animateItem() then reorder.draggedModifier(workspace) { it.id }) {
                RoutedWorkspaceCard(
                    workspace = workspace,
                    targetGeneration = state.targetGeneration,
                    screenOrigin = screenOrigin,
                    onOpenWorkspace = onOpenWorkspace,
                    onOpenTab = onOpenTab,
                    onTabMenu = onTabMenu,
                    onWsMenu = onWsMenu,
                    handleModifier = reorder.handleModifier(workspace),
                    reorderable = true,
                )
            }
        }
    }
}

/**
 * Tablet tiling of the same cards. Static: 2D drag needs its own geometry.
 * Menu anchors are window coordinates, so grid placement needs no math.
 */
@Composable
internal fun WorkspaceGrid(
    state: HomeUiState,
    columns: Int,
    onOpenWorkspace: (workspaceId: String, tabId: String?) -> Unit,
    onOpenTab: (workspaceId: String, tabId: String) -> Unit,
    screenOrigin: Offset,
    onTabMenu: (HomeTabMenuTarget) -> Unit,
    onWsMenu: (HomeWsMenuTarget) -> Unit,
) {
    val snapshot = state.snapshot ?: return
    LazyVerticalGrid(
        columns = GridCells.Fixed(columns),
        modifier = Modifier.fillMaxSize(),
        contentPadding = ListPadding,
        verticalArrangement = Arrangement.spacedBy(8.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        items(count = snapshot.workspaces.size, key = { snapshot.workspaces[it].id }) { index ->
            RoutedWorkspaceCard(
                workspace = snapshot.workspaces[index],
                targetGeneration = state.targetGeneration,
                screenOrigin = screenOrigin,
                onOpenWorkspace = onOpenWorkspace,
                onOpenTab = onOpenTab,
                onTabMenu = onTabMenu,
                onWsMenu = onWsMenu,
                reorderable = false,
            )
        }
    }
}

/** [WorkspaceCard] with its taps and long-presses turned into routes/menu targets. */
@Composable
private fun RoutedWorkspaceCard(
    workspace: Workspace,
    targetGeneration: Long,
    screenOrigin: Offset,
    onOpenWorkspace: (workspaceId: String, tabId: String?) -> Unit,
    onOpenTab: (workspaceId: String, tabId: String) -> Unit,
    onTabMenu: (HomeTabMenuTarget) -> Unit,
    onWsMenu: (HomeWsMenuTarget) -> Unit,
    reorderable: Boolean,
    handleModifier: Modifier = Modifier,
) {
    WorkspaceCard(
        workspace = workspace,
        onOpenWorkspace = { onOpenWorkspace(workspace.id, workspace.activeTabId) },
        onOpenTab = { tab -> onOpenTab(workspace.id, tab.id) },
        handleModifier = handleModifier,
        reorderable = reorderable,
        onWorkspaceLongPress = { pressWindow ->
            onWsMenu(
                HomeWsMenuTarget(
                    workspaceId = workspace.id,
                    label = workspace.label,
                    anchor = pressWindow.anchorFrom(screenOrigin),
                    targetGeneration = targetGeneration,
                ),
            )
        },
        onTabLongPress = { tab, pressWindow ->
            onTabMenu(
                HomeTabMenuTarget(
                    workspaceId = workspace.id,
                    tabId = tab.id,
                    label = tab.displayLabel(workspace.home),
                    anchor = pressWindow.anchorFrom(screenOrigin),
                    targetGeneration = targetGeneration,
                ),
            )
        },
    )
}

/**
 * One workspace: status dot on the title line, name, path in the terminal's
 * mono face, a single trailing reorder handle, and the tabs as peer chips.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun WorkspaceCard(
    workspace: Workspace,
    onOpenWorkspace: () -> Unit,
    onOpenTab: (Tab) -> Unit,
    onTabLongPress: (Tab, Offset) -> Unit,
    onWorkspaceLongPress: (Offset) -> Unit,
    modifier: Modifier = Modifier,
    /** Drag-reorder handle gesture (the list builds it; the grid passes none). */
    handleModifier: Modifier = Modifier,
    reorderable: Boolean = true,
) {
    val shape = MaterialTheme.shapes.largeIncreased
    // Opening a tab hands its chip to the terminal's tab rail, which flies it
    // into the selection pill (ChipFlights). A card tap flies the tab it opens.
    val flights = LocalChipFlights.current
    val chipBounds = remember(workspace.id) { mutableMapOf<String, Rect>() }
    val chipFill = MaterialTheme.colorScheme.surfaceContainerHigh
    val chipContent = MaterialTheme.colorScheme.onSurfaceVariant
    fun launchFlight(tab: Tab?) {
        val bounds = tab?.let { chipBounds[it.id] } ?: return
        val harness = tab.harnessNames.joinToString(",").takeIf { it.isNotEmpty() }
        flights?.launch(
            ChipFlightSource(
                key = ChipFlightKeys.tab(tab.id),
                bounds = bounds,
                label = tab.displayLabel(workspace.home).let { name -> if (harness != null) "$name · $harness" else name },
                status = tab.status,
                fill = chipFill,
                content = chipContent,
                launchedAtMs = 0L,
            ),
        )
    }
    val openWorkspace = {
        launchFlight(
            workspace.tabs.firstOrNull { it.id == workspace.activeTabId } ?: workspace.tabs.firstOrNull(),
        )
        onOpenWorkspace()
    }
    Card(
        modifier = modifier
            .fillMaxWidth()
            .animateContentSize(MaterialTheme.motionScheme.defaultSpatialSpec()),
        shape = shape,
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceContainer),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .clip(shape)
                .clickable(
                    onClickLabel = "Open ${workspace.label} in terminal",
                    onClick = openWorkspace,
                )
                .padding(start = 16.dp, top = 14.dp, end = 8.dp, bottom = 16.dp),
        ) {
            WorkspaceCardHeader(
                workspace = workspace,
                onOpenWorkspace = openWorkspace,
                onWorkspaceLongPress = onWorkspaceLongPress,
                handleModifier = handleModifier,
                reorderable = reorderable,
            )
            if (workspace.tabs.isEmpty()) {
                Text(
                    text = "No tabs. Tap to open a shell.",
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.padding(top = 4.dp),
                )
            }
            if (workspace.tabs.isNotEmpty()) {
                Spacer(Modifier.height(12.dp))
                FlowRow(
                    modifier = Modifier.padding(end = 8.dp),
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    workspace.tabs.forEach { tab ->
                        var chipOrigin by remember(tab.id) { mutableStateOf(Offset.Zero) }
                        PeerTabChip(
                            label = tab.displayLabel(workspace.home),
                            subtitle = tab.harnessNames.joinToString(",").takeIf { it.isNotEmpty() },
                            status = tab.status,
                            onClick = {
                                launchFlight(tab)
                                onOpenTab(tab)
                            },
                            modifier = Modifier
                                .onGloballyPositioned {
                                    chipOrigin = it.positionInWindow()
                                    // Unclipped rect, and only when the chip is
                                    // fully on screen: a clipped rect flew as a
                                    // squashed copy (or a bare blob at 0px).
                                    val full = Rect(chipOrigin, it.size.toSize())
                                    val visible = it.boundsInWindow()
                                    if (visible.width >= full.width - 1f && visible.height >= full.height - 1f) {
                                        chipBounds[tab.id] = full
                                    } else {
                                        chipBounds.remove(tab.id)
                                    }
                                }
                                // The flying copy replaces it until it lands.
                                .graphicsLayer {
                                    alpha = if (flights?.isFlying(ChipFlightKeys.tab(tab.id)) == true) 0f else 1f
                                },
                            onLongClick = { press -> onTabLongPress(tab, chipOrigin + press) },
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun WorkspaceCardHeader(
    workspace: Workspace,
    onOpenWorkspace: () -> Unit,
    onWorkspaceLongPress: (Offset) -> Unit,
    handleModifier: Modifier,
    reorderable: Boolean,
) {
    var headerOrigin by remember(workspace.id) { mutableStateOf(Offset.Zero) }
    var headerWidthPx by remember(workspace.id) { mutableIntStateOf(0) }
    var headerPress by remember(workspace.id) { mutableStateOf(Offset.Zero) }
    val interactions = remember(workspace.id) { MutableInteractionSource() }
    val density = LocalDensity.current
    LaunchedEffect(interactions) {
        interactions.interactions.collect { interaction ->
            if (interaction is PressInteraction.Press) headerPress = interaction.pressPosition
        }
    }
    Row(
        // Top-aligned: the dot belongs to the title line, not to the middle of
        // the title+path block.
        verticalAlignment = Alignment.Top,
        modifier = Modifier
            .onGloballyPositioned {
                headerOrigin = it.positionInWindow()
                headerWidthPx = it.size.width
            }
            .combinedClickable(
                interactionSource = interactions,
                indication = null,
                onClickLabel = "Open ${workspace.label} in terminal",
                onLongClickLabel = "${workspace.label} actions",
                onLongClick = {
                    // Presses that start on the drag handle (trailing 40dp)
                    // belong to reorder, not the menu: both detectors see the
                    // long-press, so the menu yields that strip or every drag
                    // would also open it.
                    val handleStripPx = with(density) { (if (reorderable) 40.dp else 0.dp).toPx() }
                    if (headerPress.x < headerWidthPx - handleStripPx) {
                        onWorkspaceLongPress(headerOrigin + headerPress)
                    }
                },
                onClick = onOpenWorkspace,
            ),
    ) {
        StatusDot(
            status = workspace.status,
            diameter = 12.dp,
            describe = false,
            modifier = Modifier.padding(top = 7.dp),
        )
        Column(
            modifier = Modifier
                .weight(1f)
                .padding(start = 12.dp, end = 4.dp)
                .semantics {
                    contentDescription =
                        "${workspace.label}, ${workspace.status.contentDescription()}"
                },
        ) {
            Text(
                text = workspace.label,
                style = MaterialTheme.typography.titleLarge,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            workspace.displayPath?.let { path ->
                Text(
                    text = path,
                    style = HerdrMonoSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.padding(top = 2.dp),
                )
            }
        }
        // One trailing control. A chevron used to sit beside it, repeating what
        // the whole card already says (tap opens) with a look-alike glyph.
        if (reorderable) {
            Icon(
                imageVector = Icons.Filled.DragHandle,
                contentDescription = "Reorder ${workspace.label}",
                // onSurfaceVariant, not outline: the handle is a control and
                // needs 3:1 (Midnight's outline is 2.1:1 on its card).
                tint = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier
                    .then(handleModifier)
                    .size(40.dp)
                    .padding(8.dp),
            )
        }
    }
}
