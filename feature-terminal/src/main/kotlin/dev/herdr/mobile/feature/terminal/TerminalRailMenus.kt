package dev.herdr.mobile.feature.terminal

import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.Saver
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue

private val TabMenuTargetSaver: Saver<TabMenuTarget?, Any> = Saver(
    save = { target ->
        target?.let { listOf(it.workspaceId, it.tabId, it.label, it.targetGeneration) }
    },
    restore = { raw ->
        val parts = raw as? List<*> ?: return@Saver null
        if (parts.size != 4) null
        else TabMenuTarget(
            workspaceId = parts[0] as? String ?: return@Saver null,
            tabId = parts[1] as? String ?: return@Saver null,
            label = parts[2] as? String ?: return@Saver null,
            targetGeneration = parts[3] as? Long ?: return@Saver null,
        )
    },
)

private val WorkspaceMenuTargetSaver: Saver<WorkspaceMenuTarget?, Any> = Saver(
    save = { target ->
        target?.let { listOf(it.workspaceId, it.label, it.targetGeneration) }
    },
    restore = { raw ->
        val parts = raw as? List<*> ?: return@Saver null
        if (parts.size != 3) null
        else WorkspaceMenuTarget(
            workspaceId = parts[0] as? String ?: return@Saver null,
            label = parts[1] as? String ?: return@Saver null,
            targetGeneration = parts[2] as? Long ?: return@Saver null,
        )
    },
)

/** The workspace, tab and pane rails with their menus and dialogs. */
@Composable
internal fun TerminalRails(
    state: TerminalUiState,
    viewModel: TerminalViewModel,
    onNavigateHome: () -> Unit,
    onSummonKeyboard: () -> Unit,
) {
    var tabMenu by rememberSaveable(stateSaver = TabMenuTargetSaver) {
        mutableStateOf<TabMenuTarget?>(null)
    }
    var renameTarget by rememberSaveable(stateSaver = TabMenuTargetSaver) {
        mutableStateOf<TabMenuTarget?>(null)
    }
    var workspaceMenu by rememberSaveable(stateSaver = WorkspaceMenuTargetSaver) {
        mutableStateOf<WorkspaceMenuTarget?>(null)
    }
    var workspaceRenameTarget by rememberSaveable(stateSaver = WorkspaceMenuTargetSaver) {
        mutableStateOf<WorkspaceMenuTarget?>(null)
    }
    var workspaceCloseTarget by rememberSaveable(stateSaver = WorkspaceMenuTargetSaver) {
        mutableStateOf<WorkspaceMenuTarget?>(null)
    }

    WorkspaceRail(
        state = state,
        onNavigateHome = onNavigateHome,
        onSelectWorkspace = { workspaceId ->
            val snapshot = state.snapshot ?: return@WorkspaceRail
            val workspace = snapshot.workspace(workspaceId) ?: return@WorkspaceRail
            val tab = workspace.tabs.firstOrNull { it.id == workspace.activeTabId }
                ?: workspace.tabs.firstOrNull()
            if (tab == null) {
                viewModel.openEmptyWorkspace(workspaceId, state.targetGeneration)
                return@WorkspaceRail
            }
            val pane = tab.activePane ?: return@WorkspaceRail
            viewModel.openTarget(TerminalTarget(workspaceId, tab.id, pane.id))
        },
        onMoveWorkspace = { workspaceId, to ->
            viewModel.moveWorkspace(workspaceId, to, state.targetGeneration)
        },
        onWorkspaceLongPress = { workspaceId, label ->
            workspaceMenu = WorkspaceMenuTarget(workspaceId, label, state.targetGeneration)
        },
        menuTarget = workspaceMenu,
        onDismissMenu = { workspaceMenu = null },
        onRenameMenu = {
            workspaceRenameTarget = it
            workspaceMenu = null
        },
        onCloseMenu = {
            workspaceCloseTarget = it
            workspaceMenu = null
        },
        resetKey = state.reorderReset,
    )
    TabRail(
        state = state,
        onSelectTab = { workspaceId, tabId -> viewModel.openTab(workspaceId, tabId) },
        onSummonKeyboard = onSummonKeyboard,
        onAddTab = {
            val workspaceId = state.target?.workspaceId ?: return@TabRail
            viewModel.createTab(workspaceId, label = null, state.targetGeneration)
        },
        onTabLongPress = { workspaceId, tabId, label ->
            tabMenu = TabMenuTarget(workspaceId, tabId, label, state.targetGeneration)
        },
        menuTarget = tabMenu,
        onDismissMenu = { tabMenu = null },
        onRenameMenu = {
            renameTarget = it
            tabMenu = null
        },
        onCloseMenu = {
            viewModel.closeTab(it.workspaceId, it.tabId, it.targetGeneration)
            tabMenu = null
        },
        onMoveTab = { tabId, to ->
            val workspaceId = state.target?.workspaceId ?: return@TabRail
            viewModel.moveTab(workspaceId, tabId, to, state.targetGeneration)
        },
        resetKey = state.reorderReset,
    )
    // A tab can hold several Herdr panes; the tab rail always opens the
    // active one, so this is the only way to reach the others.
    state.tab?.takeIf { it.panes.size > 1 }?.let { tab ->
        val workspaceId = state.target?.workspaceId
        if (workspaceId != null) {
            PaneRail(
                panes = tab.panes,
                activePaneId = state.target?.paneId,
                onSelectPane = { paneId ->
                    viewModel.openTarget(
                        TerminalTarget(workspaceId, tab.id, paneId),
                    )
                },
            )
        }
    }

    renameTarget?.let { target ->
        RenameDialog(
            title = "Rename tab",
            initial = target.label,
            onDismiss = { renameTarget = null },
            onConfirm = { label ->
                viewModel.renameTab(target.tabId, label, target.targetGeneration)
                renameTarget = null
            },
        )
    }
    workspaceRenameTarget?.let { target ->
        RenameDialog(
            title = "Rename workspace",
            initial = target.label,
            onDismiss = { workspaceRenameTarget = null },
            onConfirm = { label ->
                viewModel.renameWorkspace(target.workspaceId, label, target.targetGeneration)
                workspaceRenameTarget = null
            },
        )
    }
    workspaceCloseTarget?.let { target ->
        WorkspaceCloseDialog(
            label = target.label,
            onDismiss = { workspaceCloseTarget = null },
            onConfirm = {
                viewModel.closeWorkspace(target.workspaceId, target.targetGeneration)
                workspaceCloseTarget = null
            },
        )
    }
}
