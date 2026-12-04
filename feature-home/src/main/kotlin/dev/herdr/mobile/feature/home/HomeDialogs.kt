package dev.herdr.mobile.feature.home

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.size
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp

/** Which Home tab a long-press menu refers to. */
internal data class HomeTabMenuTarget(
    val workspaceId: String,
    val tabId: String,
    val label: String,
    val anchor: IntOffset,
    /** Target that produced this row; destructive menu actions carry it. */
    val targetGeneration: Long,
)

/** Which Home workspace a long-press menu refers to. */
internal data class HomeWsMenuTarget(
    val workspaceId: String,
    val label: String,
    val anchor: IntOffset,
    /** Target that produced this row; destructive menu actions carry it. */
    val targetGeneration: Long,
)

/**
 * Every menu and dialog Home can show, driven by the screen's targets. Kept
 * out of [HomeScreen] so the screen reads as layout only.
 */
@Composable
internal fun HomeMenusAndDialogs(
    viewModel: HomeViewModel,
    tabMenu: HomeTabMenuTarget?,
    onTabMenuChange: (HomeTabMenuTarget?) -> Unit,
    wsMenu: HomeWsMenuTarget?,
    onWsMenuChange: (HomeWsMenuTarget?) -> Unit,
    showCreate: Boolean,
    onShowCreateChange: (Boolean) -> Unit,
    connectionDetail: String?,
    showConnectionDetail: Boolean,
    onDismissConnectionDetail: () -> Unit,
) {
    var renameTab by remember { mutableStateOf<HomeTabMenuTarget?>(null) }
    var renameWs by remember { mutableStateOf<HomeWsMenuTarget?>(null) }
    var closeWs by remember { mutableStateOf<HomeWsMenuTarget?>(null) }

    tabMenu?.let { target ->
        AnchoredActionsMenu(
            anchor = target.anchor,
            label = target.label,
            onDismiss = { onTabMenuChange(null) },
            onRename = {
                renameTab = target
                onTabMenuChange(null)
            },
            onClose = {
                viewModel.closeTab(target.tabId, target.targetGeneration)
                onTabMenuChange(null)
            },
        )
    }
    renameTab?.let { target ->
        RenameDialog(
            key = target.tabId,
            title = "Rename tab",
            fieldLabel = "Tab name",
            initial = target.label,
            onDismiss = { renameTab = null },
            onConfirm = { label ->
                viewModel.renameTab(target.tabId, label, target.targetGeneration)
                renameTab = null
            },
        )
    }
    wsMenu?.let { target ->
        AnchoredActionsMenu(
            anchor = target.anchor,
            label = target.label,
            onDismiss = { onWsMenuChange(null) },
            onRename = {
                renameWs = target
                onWsMenuChange(null)
            },
            onClose = {
                closeWs = target
                onWsMenuChange(null)
            },
        )
    }
    renameWs?.let { target ->
        RenameDialog(
            key = target.workspaceId,
            title = "Rename workspace",
            fieldLabel = "Workspace name",
            initial = target.label,
            onDismiss = { renameWs = null },
            onConfirm = { label ->
                viewModel.renameWorkspace(target.workspaceId, label, target.targetGeneration)
                renameWs = null
            },
        )
    }
    closeWs?.let { target ->
        CloseWorkspaceDialog(
            label = target.label,
            onDismiss = { closeWs = null },
            onConfirm = {
                viewModel.closeWorkspace(target.workspaceId, target.targetGeneration)
                closeWs = null
            },
        )
    }
    if (showCreate) {
        CreateWorkspaceDialog(
            onDismiss = { onShowCreateChange(false) },
            onConfirm = { label, cwd ->
                viewModel.createWorkspace(label, cwd)
                onShowCreateChange(false)
            },
        )
    }
    if (showConnectionDetail) {
        ConnectionDetailDialog(
            error = connectionDetail,
            onRetry = {
                onDismissConnectionDetail()
                viewModel.retry()
            },
            onDismiss = onDismissConnectionDetail,
        )
    }
}

/**
 * Rename/Close at the press point. Unanchored menus render at the window
 * origin, so a 1dp box sits at [anchor] (press point relative to the screen).
 */
@Composable
private fun AnchoredActionsMenu(
    anchor: IntOffset,
    label: String,
    onDismiss: () -> Unit,
    onRename: () -> Unit,
    onClose: () -> Unit,
) {
    Box(
        modifier = Modifier
            .offset { anchor }
            .size(1.dp),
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
}

@Composable
private fun RenameDialog(
    key: String,
    title: String,
    fieldLabel: String,
    initial: String,
    onDismiss: () -> Unit,
    onConfirm: (String) -> Unit,
) {
    var label by remember(key) { mutableStateOf(initial) }
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(title) },
        text = {
            OutlinedTextField(
                value = label,
                onValueChange = { label = it },
                label = { Text(fieldLabel) },
                singleLine = true,
            )
        },
        confirmButton = {
            TextButton(
                onClick = { onConfirm(label) },
                enabled = label.trim().isNotEmpty(),
            ) {
                Text("Rename")
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) { Text("Cancel") }
        },
    )
}

@Composable
private fun CloseWorkspaceDialog(
    label: String,
    onDismiss: () -> Unit,
    onConfirm: () -> Unit,
) {
    // Unlike a tab, a workspace holds every tab — closing stops all its
    // agents. Confirm explicitly; there is no undo.
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text("Close workspace?") },
        text = { Text("\"$label\" and all its tabs will be closed. Running agents stop.") },
        confirmButton = {
            // Destructive: the only place the error role appears in a dialog.
            TextButton(
                onClick = onConfirm,
                colors = ButtonDefaults.textButtonColors(
                    contentColor = MaterialTheme.colorScheme.error,
                ),
            ) { Text("Close") }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) { Text("Cancel") }
        },
    )
}

@Composable
private fun CreateWorkspaceDialog(
    onDismiss: () -> Unit,
    onConfirm: (label: String?, cwd: String?) -> Unit,
) {
    var label by rememberSaveable { mutableStateOf("") }
    var cwd by rememberSaveable { mutableStateOf("") }
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text("New workspace") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                OutlinedTextField(
                    value = label,
                    onValueChange = { label = it },
                    label = { Text("Name (optional)") },
                    singleLine = true,
                )
                OutlinedTextField(
                    value = cwd,
                    onValueChange = { cwd = it },
                    label = { Text("Directory (optional)") },
                    placeholder = { Text("~/project") },
                    singleLine = true,
                )
            }
        },
        confirmButton = {
            TextButton(onClick = { onConfirm(label.ifBlank { null }, cwd.ifBlank { null }) }) {
                Text("Create")
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) { Text("Cancel") }
        },
    )
}

@Composable
private fun ConnectionDetailDialog(
    error: String?,
    onRetry: () -> Unit,
    onDismiss: () -> Unit,
) {
    // The body hides Retry when there is no profile; the detail dialog must
    // make the same decision or the user retries a missing config.
    val unconfigured = isUnconfigured(error)
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(if (unconfigured) "No host configured" else "Can't connect") },
        text = { Text(error ?: "The daemon is not reachable.") },
        confirmButton = {
            if (!unconfigured) {
                TextButton(onClick = onRetry) { Text("Retry") }
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) { Text("Close") }
        },
    )
}
