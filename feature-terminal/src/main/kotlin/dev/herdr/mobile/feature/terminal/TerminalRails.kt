package dev.herdr.mobile.feature.terminal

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
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.unit.dp
import dev.herdr.mobile.core.designsystem.StatusChip
import dev.herdr.mobile.core.designsystem.rememberReorderState
import dev.herdr.mobile.core.model.Pane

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
        LazyRow(
            state = reorder.listState,
            modifier = Modifier
                .weight(1f)
                .nestedScroll(reorder.scrollBlocker),
            horizontalArrangement = Arrangement.spacedBy(4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            items(items = reorder.order.value, key = { it.id }) { workspace ->
                Box(modifier = Modifier.animateItem() then reorder.draggedModifier(workspace) { it.id }) {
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
    // Keyboard and + stay pinned right while the tab chips scroll under them.
    Rail(modifier) {
        val reorder = rememberReorderState(
            items = workspace.tabs,
            key = { it.id },
            onDrop = { tab, to -> onMoveTab(tab.id, to) },
            // Menu opens on UP-after-press, not on press: an open popup steals
            // the gesture stream and drag-takeover becomes impossible.
            onLongPressWithoutMove = { tab ->
                onTabLongPress(workspace.id, tab.id, tab.displayLabel)
            },
        )
        LaunchedEffect(resetKey) { reorder.resetTo(workspace.tabs) }
        LazyRow(
            state = reorder.listState,
            modifier = Modifier
                .weight(1f)
                .nestedScroll(reorder.scrollBlocker),
            horizontalArrangement = Arrangement.spacedBy(4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            items(items = reorder.order.value, key = { it.id }) { tab ->
                val harness = tab.harnessNames.joinToString(",").takeIf { it.isNotEmpty() }
                Box(modifier = Modifier.animateItem() then reorder.draggedModifier(tab) { it.id }) {
                    StatusChip(
                        label = if (harness != null) "${tab.displayLabel} · $harness" else tab.displayLabel,
                        status = tab.status,
                        selected = tab.id == state.target?.tabId,
                        modifier = reorder.handleModifier(tab),
                        onClick = { onSelectTab(workspace.id, tab.id) },
                        // Consume long-presses (the menu opens on UP via the drag
                        // detector instead): without this a dwell falls through
                        // to tap and the UP races the drag-end callback.
                        onLongClick = {},
                        onMenuAction = { onTabLongPress(workspace.id, tab.id, tab.displayLabel) },
                        unselectedContainer = Color.Transparent,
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
        RailIconButton(Icons.Filled.Keyboard, "Terminal keyboard", onSummonKeyboard)
        RailIconButton(Icons.Filled.Add, "New tab in ${workspace.label}", onAddTab)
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
    LazyRow(
        modifier = modifier.fillMaxWidth(),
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
            )
        }
    }
}
