package dev.herdr.mobile.feature.settings

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.herdr.mobile.core.designsystem.HerdrMonoSmall
import dev.herdr.mobile.core.designsystem.HerdrPageGutter
import dev.herdr.mobile.core.designsystem.HerdrTextInset
import dev.herdr.mobile.core.designsystem.LocalUiCopy
import dev.herdr.mobile.core.designsystem.ScreenHeader
import dev.herdr.mobile.core.model.HostProfile

/**
 * Settings: Appearance, Connection, Terminal, Notifications as M3 Expressive
 * segmented groups under the shared screen header.
 *
 * Secrets never appear here: private keys and tokens are referenced by label only and
 * edited through import dialogs that write straight to the keystore-backed store.
 */
@Composable
fun SettingsScreen(
    viewModel: SettingsViewModel,
    modifier: Modifier = Modifier,
) {
    val ui by viewModel.uiState.collectAsStateWithLifecycle()
    val settings = ui.settings
    // Rotation must not close the editor or discard its saveable fields.
    var editingProfileId by rememberSaveable { mutableStateOf<String?>(null) }
    var showAddProfile by rememberSaveable { mutableStateOf(false) }
    val editingProfile = editingProfileId?.let { id ->
        settings.hostProfiles.firstOrNull { it.id == id }
    }

    LazyColumn(
        modifier = modifier.fillMaxSize(),
        // Sections carry the page gutter themselves so the header shares
        // Home's exact title position.
        contentPadding = PaddingValues(bottom = 24.dp),
    ) {
        item(key = "title") { ScreenHeader(title = "Settings") }
        ui.error?.let { message ->
            item(key = "error") {
                Text(
                    text = LocalUiCopy.current.render(message),
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.error,
                    modifier = Modifier.padding(
                        horizontal = HerdrPageGutter + HerdrTextInset,
                        vertical = 4.dp,
                    ),
                )
            }
        }
        settingsAppearanceSection(settings, viewModel)
        settingsConnectionSection(
            settings = settings,
            testResult = ui.testResult,
            testing = ui.testing,
            daemonUpdate = ui.daemonUpdate,
            onEditProfile = { editingProfileId = it.id },
            onAddProfile = { showAddProfile = true },
            viewModel = viewModel,
        )
        settingsTerminalSection(settings, viewModel)
        settingsNotificationsSection(settings, viewModel)
    }

    editingProfile?.let { profile ->
        ProfileEditorDialog(
            profile = profile,
            onDismiss = { editingProfileId = null },
            onSave = { updated, password, token, keyPem, keyLabel ->
                viewModel.saveProfileWithSecrets(
                    updated, password, token, keyPem, keyLabel, isNew = false,
                )
                editingProfileId = null
            },
        )
    }
    if (showAddProfile) {
        ProfileEditorDialog(
            profile = HostProfile(
                id = viewModel.newProfileId(),
                label = "New host",
                host = "",
                username = "",
            ),
            onDismiss = { showAddProfile = false },
            onSave = { created, password, token, keyPem, keyLabel ->
                viewModel.saveProfileWithSecrets(
                    created, password, token, keyPem, keyLabel, isNew = true,
                )
                showAddProfile = false
            },
        )
    }
    ui.pendingHostKey?.let { pending ->
        AlertDialog(
            onDismissRequest = { viewModel.dismissHostKey() },
            title = { Text("Unknown host key") },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    Text("${pending.host} presented a key this phone has never seen.")
                    // A fingerprint is terminal text: compare it character
                    // by character, in the same face ssh-keyscan prints.
                    Text(
                        pending.fingerprint,
                        style = HerdrMonoSmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    Text(
                        "Compare it with the server's key (ssh-keyscan, Termux, or your " +
                            "admin), then approve. A changed key on a known host is rejected " +
                            "outright and never shows this dialog.",
                    )
                }
            },
            confirmButton = {
                TextButton(onClick = { viewModel.approveHostKey() }) {
                    Text("Approve & retry")
                }
            },
            dismissButton = {
                TextButton(onClick = { viewModel.dismissHostKey() }) {
                    Text("Reject")
                }
            },
        )
    }
}
