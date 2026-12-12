package dev.herdr.mobile.feature.terminal

import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.core.FiniteAnimationSpec
import androidx.compose.animation.core.Spring
import androidx.compose.animation.core.VisibilityThreshold
import androidx.compose.animation.core.spring
import androidx.compose.animation.SizeTransform
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.slideOutHorizontally
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Home
import androidx.compose.material.icons.filled.Keyboard
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3ExpressiveApi
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.IconButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.positionInWindow
import androidx.compose.ui.unit.toSize
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import dev.herdr.mobile.core.designsystem.ChipFlightKeys
import dev.herdr.mobile.core.designsystem.LocalChipFlights
import dev.herdr.mobile.core.designsystem.StatusChip
import dev.herdr.mobile.core.designsystem.railIndicator
import dev.herdr.mobile.core.designsystem.rememberRailIndicator
import dev.herdr.mobile.core.designsystem.rememberReorderState
import dev.herdr.mobile.core.model.Pane
import dev.herdr.mobile.core.model.Workspace

/**
 * Placement animation for rail chips. The dragged chip gets none: it is glued
 * to the finger by its drag translation, and a placement glide from its old
 * slot on every hop pulled it (and the selection pill) away from the finger.
 */
private fun railPlacement(dragging: Boolean): FiniteAnimationSpec<IntOffset>? =
    if (dragging) {
        null
    } else {
        spring(
            stiffness = Spring.StiffnessMediumLow,
            visibilityThreshold = IntOffset.VisibilityThreshold,
        )
    }

/** Room left beside a chip scrolled into view on selection. */
private val RailRevealMargin = 24.dp

/** Which tab a long-press menu refers to. */
internal data class TabMenuTarget(
    val workspaceId: String,
    val tabId: String,
    val label: String,
    val targetGeneration: Long,
)

/** Which workspace a long-press menu refers to. */
internal data class WorkspaceMenuTarget(
    val workspaceId: String,
    val label: String,
    val targetGeneration: Long,
)

/**
 * A rail: one row of chips that scrolls under its pinned controls. Rails never
 * grow under selection; overflow scrolls horizontally. Unselected chips have no
 * surface (only the selection does), so a rail reads as a line of labels.
 */
@Composable
private fun Rail(
    modifier: Modifier = Modifier,
    content: @Composable RowScope.() -> Unit,
) {
    Row(
        modifier = modifier
            .fillMaxWidth()
            .padding(horizontal = 12.dp, vertical = 2.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalAlignment = Alignment.CenterVertically,
        content = content,
    )
}

@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
private fun RailIconButton(
    icon: ImageVector,
    contentDescription: String,
    onClick: () -> Unit,
) {
    IconButton(
        onClick = onClick,
        shapes = IconButtonDefaults.shapes(),
        modifier = Modifier.size(40.dp),
    ) {
        Icon(
            imageVector = icon,
            contentDescription = contentDescription,
            tint = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}

/**
 * Rename/Close for a chip. It lives inside the chip's box so Compose anchors
 * the popup to the chip and clamps it on screen (window-offset math used to
 * miss silently for some workspaces).
 */
@Composable
private fun ChipActionsMenu(
    label: String,
    onDismiss: () -> Unit,
    onRename: () -> Unit,
    onClose: () -> Unit,
) {
    DropdownMenu(
        expanded = true,
        onDismissRequest = onDismiss,
        shape = MaterialTheme.shapes.large,
    ) {
        DropdownMenuItem(text = { Text("Rename \"$label\"") }, onClick = onRename)
        DropdownMenuItem(text = { Text("Close \"$label\"") }, onClick = onClose)
    }
}

@Composable
internal fun WorkspaceRail(
    state: TerminalUiState,
    onNavigateHome: () -> Unit,
    onSelectWorkspace: (String) -> Unit,
    onMoveWorkspace: (workspaceId: String, toIndex: Int) -> Unit,
    onWorkspaceLongPress: (workspaceId: String, label: String) -> Unit,
    menuTarget: WorkspaceMenuTarget?,
    onDismissMenu: () -> Unit,
    onRenameMenu: (WorkspaceMenuTarget) -> Unit,
    onCloseMenu: (WorkspaceMenuTarget) -> Unit,
    modifier: Modifier = Modifier,
    resetKey: Long = 0,
) {
    val snapshot = state.snapshot ?: return
    // Home stays pinned left while the workspace chips scroll under it.
    Rail(modifier) {
        RailIconButton(Icons.Filled.Home, "Back to Home", onNavigateHome)
        val reorder = rememberReorderState(
            items = snapshot.workspaces,
            key = { it.id },
            onDrop = { ws, to -> onMoveWorkspace(ws.id, to) },
            // Menu opens on UP-after-press (see TabRail): a press-time popup
            // would steal the gesture stream from the drag takeover.
            onLongPressWithoutMove = { ws -> onWorkspaceLongPress(ws.id, ws.label) },
        )
        LaunchedEffect(resetKey) { reorder.resetTo(snapshot.workspaces) }
        val selectedId = state.target?.workspaceId
        val indicator = rememberRailIndicator(
            listState = reorder.listState,
            selectedKey = selectedId,
            selectedIndex = reorder.order.value.indexOfFirst { it.id == selectedId },
            revealMarginPx = with(LocalDensity.current) { RailRevealMargin.toPx() },
            draggingKey = { reorder.draggingKey.value },
        )
        LazyRow(
            state = reorder.listState,
            modifier = Modifier
                .weight(1f)
                .railIndicator(
                    indicator = indicator,
                    listState = reorder.listState,
                    color = MaterialTheme.colorScheme.secondaryContainer,
                    follow = reorder::dragFollowPx,
                )
                .nestedScroll(reorder.scrollBlocker),
            horizontalArrangement = Arrangement.spacedBy(4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            items(items = reorder.order.value, key = { it.id }) { workspace ->
                Box(modifier = Modifier.animateItem(placementSpec = railPlacement(reorder.isDragging(workspace) { it.id })) then reorder.draggedModifier(workspace) { it.id }) {
                    StatusChip(
                        label = workspace.label,
                        status = workspace.status,
                        selected = workspace.id == state.target?.workspaceId,
                        modifier = reorder.handleModifier(workspace),
                        onClick = { onSelectWorkspace(workspace.id) },
                        // Consume long-presses: the menu opens on UP via the
                        // reorder detector, like the tab rail.
                        onLongClick = {},
                        onMenuAction = { onWorkspaceLongPress(workspace.id, workspace.label) },
                        unselectedContainer = Color.Transparent,
                        selectedContainer = Color.Transparent,
                    )
                    menuTarget?.takeIf { it.workspaceId == workspace.id }?.let { target ->
                        ChipActionsMenu(
                            label = target.label,
                            onDismiss = onDismissMenu,
                            onRename = { onRenameMenu(target) },
                            onClose = { onCloseMenu(target) },
                        )
                    }
                }
            }
        }
    }
}

@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
internal fun TabRail(
    state: TerminalUiState,
    onSelectTab: (workspaceId: String, tabId: String) -> Unit,
    onSummonKeyboard: () -> Unit,
    onAddTab: () -> Unit,
    onTabLongPress: (workspaceId: String, tabId: String, label: String) -> Unit,
    onMoveTab: (tabId: String, toIndex: Int) -> Unit,
    menuTarget: TabMenuTarget?,
    onDismissMenu: () -> Unit,
    onRenameMenu: (TabMenuTarget) -> Unit,
    onCloseMenu: (TabMenuTarget) -> Unit,
    modifier: Modifier = Modifier,
    resetKey: Long = 0,
) {
    val workspace = state.workspace ?: return
    val motion = MaterialTheme.motionScheme
    // Keyboard and + stay pinned right while the tab chips scroll under them.
    Rail(modifier) {
        // A workspace switch slides the whole tab row on the same axis as the
        // terminal below it. Per-item fades overlapped the two workspaces'
        // labels ("dev" over "server") for a few frames.
        AnimatedContent(
            targetState = workspace,
            contentKey = { it.id },
            modifier = Modifier.weight(1f),
            transitionSpec = {
                val order = state.snapshot?.workspaces.orEmpty()
                val from = order.indexOfFirst { it.id == initialState.id }
                val to = order.indexOfFirst { it.id == targetState.id }
                val dir = if (from < 0 || to < 0) 0 else to.compareTo(from).coerceIn(-1, 1)
                val slide = motion.defaultSpatialSpec<IntOffset>()
                (
                    slideInHorizontally(slide) { width -> dir * width / 6 } +
                        fadeIn(motion.defaultEffectsSpec())
                    ) togetherWith (
                    slideOutHorizontally(slide) { width -> -dir * width / 6 } +
                        fadeOut(motion.fastEffectsSpec())
                    ) using SizeTransform(clip = true)
            },
            label = "tab-rail-workspace",
        ) { workspace ->
            TabChips(
                workspace = workspace,
                state = state,
                onSelectTab = onSelectTab,
                onTabLongPress = onTabLongPress,
                onMoveTab = onMoveTab,
                menuTarget = menuTarget,
                onDismissMenu = onDismissMenu,
                onRenameMenu = onRenameMenu,
                onCloseMenu = onCloseMenu,
                resetKey = resetKey,
            )
        }
        RailIconButton(Icons.Filled.Keyboard, "Terminal keyboard", onSummonKeyboard)
        RailIconButton(Icons.Filled.Add, "New tab in ${workspace.label}", onAddTab)
    }
}

/** One workspace's tab chips; the unit [TabRail] slides on a workspace switch. */
@Composable
private fun TabChips(
    workspace: Workspace,
    state: TerminalUiState,
    onSelectTab: (workspaceId: String, tabId: String) -> Unit,
    onTabLongPress: (workspaceId: String, tabId: String, label: String) -> Unit,
    onMoveTab: (tabId: String, toIndex: Int) -> Unit,
    menuTarget: TabMenuTarget?,
    onDismissMenu: () -> Unit,
    onRenameMenu: (TabMenuTarget) -> Unit,
    onCloseMenu: (TabMenuTarget) -> Unit,
    resetKey: Long,
) {
    val flights = LocalChipFlights.current
    val flying = flights?.anyInbound == true
    val pillFill = MaterialTheme.colorScheme.secondaryContainer
    val pillContent = MaterialTheme.colorScheme.onSecondaryContainer
    val reorder = rememberReorderState(
        items = workspace.tabs,
        key = { it.id },
        onDrop = { tab, to -> onMoveTab(tab.id, to) },
        // Menu opens on UP-after-press, not on press: an open popup steals
        // the gesture stream and drag-takeover becomes impossible.
        onLongPressWithoutMove = { tab ->
            onTabLongPress(workspace.id, tab.id, tab.displayLabel(workspace.home))
        },
    )
    LaunchedEffect(resetKey) { reorder.resetTo(workspace.tabs) }
    val selectedId = state.target?.tabId
    val indicator = rememberRailIndicator(
        listState = reorder.listState,
        selectedKey = selectedId,
        selectedIndex = reorder.order.value.indexOfFirst { it.id == selectedId },
        revealMarginPx = with(LocalDensity.current) { RailRevealMargin.toPx() },
        draggingKey = { reorder.draggingKey.value },
    )
    LazyRow(
        state = reorder.listState,
        modifier = Modifier
            .fillMaxWidth()
            .railIndicator(
                indicator = indicator,
                listState = reorder.listState,
                // Hidden while a chip from Home is flying in to become it.
                color = if (flying) Color.Transparent else pillFill,
                follow = reorder::dragFollowPx,
            )
            .nestedScroll(reorder.scrollBlocker),
        horizontalArrangement = Arrangement.spacedBy(4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        items(items = reorder.order.value, key = { it.id }) { tab ->
            val harness = tab.harnessNames.joinToString(",").takeIf { it.isNotEmpty() }
            Box(modifier = Modifier.animateItem(placementSpec = railPlacement(reorder.isDragging(tab) { it.id })) then reorder.draggedModifier(tab) { it.id }) {
                StatusChip(
                    label = tab.displayLabel(workspace.home).let { name -> if (harness != null) "$name · $harness" else name },
                    status = tab.status,
                    selected = tab.id == state.target?.tabId,
                    modifier = reorder.handleModifier(tab).let { chip ->
                        if (tab.id != state.target?.tabId || flights == null) {
                            chip
                        } else {
                            val key = ChipFlightKeys.tab(tab.id)
                            // The landing spot for a chip opened from Home;
                            // the real chip shows once the copy is down.
                            chip
                                .onGloballyPositioned {
                                    // Unclipped: a chip half under the rail
                                    // edge must not squash the copy; the
                                    // reveal scroll moves it in and retargets.
                                    flights.land(
                                        key,
                                        Rect(it.positionInWindow(), it.size.toSize()),
                                        pillFill,
                                        pillContent,
                                    )
                                }
                                .graphicsLayer { alpha = if (flights.isInbound(key)) 0f else 1f }
                        }
                    },
                    onClick = { onSelectTab(workspace.id, tab.id) },
                    // Consume long-presses (the menu opens on UP via the drag
                    // detector instead): without this a dwell falls through
                    // to tap and the UP races the drag-end callback.
                    onLongClick = {},
                    onMenuAction = { onTabLongPress(workspace.id, tab.id, tab.displayLabel(workspace.home)) },
                    unselectedContainer = Color.Transparent,
                    selectedContainer = Color.Transparent,
                )
                menuTarget?.takeIf { it.tabId == tab.id }?.let { target ->
                    ChipActionsMenu(
                        label = target.label,
                        onDismiss = onDismissMenu,
                        onRename = { onRenameMenu(target) },
                        onClose = { onCloseMenu(target) },
                    )
                }
            }
        }
    }
}

/**
 * Pane switcher for a tab that holds more than one Herdr pane.
 *
 * The tab rail only opens a tab's *active* pane, so without this a split tab
 * was reachable from Home but not from inside the terminal. Rendered only when
 * there is something to switch, so single-pane tabs look exactly as before.
 */
@Composable
internal fun PaneRail(
    panes: List<Pane>,
    activePaneId: String?,
    onSelectPane: (paneId: String) -> Unit,
    modifier: Modifier = Modifier,
) {
    if (panes.size < 2) return
    val listState = rememberLazyListState()
    val indicator = rememberRailIndicator(
        listState = listState,
        selectedKey = activePaneId,
        selectedIndex = panes.indexOfFirst { it.id == activePaneId },
        revealMarginPx = with(LocalDensity.current) { RailRevealMargin.toPx() },
    )
    LazyRow(
        state = listState,
        modifier = modifier
            .fillMaxWidth()
            .railIndicator(indicator, listState, MaterialTheme.colorScheme.secondaryContainer),
        horizontalArrangement = Arrangement.spacedBy(4.dp),
        contentPadding = PaddingValues(horizontal = 12.dp, vertical = 2.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        itemsIndexed(panes, key = { _, pane -> pane.id }) { index, pane ->
            // Position first: split panes often share one title ("user@host:
            // /tmp"), so the number is the only thing that tells them apart.
            val name = pane.label?.takeIf { it.isNotBlank() }
                ?: pane.agent?.takeIf { it.isNotBlank() }
            StatusChip(
                label = if (name != null) "${index + 1} · $name" else "${index + 1}",
                status = pane.status,
                selected = pane.id == activePaneId,
                onClick = { onSelectPane(pane.id) },
                unselectedContainer = Color.Transparent,
                selectedContainer = Color.Transparent,
            )
        }
    }
}
