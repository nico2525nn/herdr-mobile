package dev.herdr.mobile.feature.settings

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.outlined.Delete
import androidx.compose.material3.ExperimentalMaterial3ExpressiveApi
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LoadingIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import dev.herdr.mobile.core.designsystem.SettingsRow
import dev.herdr.mobile.core.designsystem.SettingsSection
import dev.herdr.mobile.core.designsystem.SettingsValue
import dev.herdr.mobile.core.designsystem.text
import dev.herdr.mobile.core.model.AppSettings
import dev.herdr.mobile.core.model.BackendMode
import dev.herdr.mobile.core.model.ConnectionTestResult
import dev.herdr.mobile.core.model.HostProfile
import dev.herdr.mobile.core.model.TransportMode

internal fun LazyListScope.settingsConnectionSection(
    settings: AppSettings,
    testResult: ConnectionTestResult?,
    testing: Boolean,
    daemonUpdate: DaemonUpdateState,
    onEditProfile: (HostProfile) -> Unit,
    onAddProfile: () -> Unit,
    viewModel: SettingsViewModel,
) {
    val activeProfile = settings.hostProfiles.firstOrNull { it.id == settings.activeProfileId }
        ?: settings.hostProfiles.firstOrNull()
    val backendMode = settings.activeBackendMode
    item(key = "connection") {
        SettingsSection(title = "Connection") {
            EnumRow(
                headline = "Transport",
                supporting = if (settings.transportMode == TransportMode.SSH) {
                    "SSH tunnel to the daemon"
                } else {
                    "Direct tailnet connection"
                },
                value = settings.transportMode.displayName,
                options = TransportMode.entries.map { it to it.displayName },
                onSelect = { viewModel.setTransportMode(it) },
            )
            EnumRow(
                headline = "Backend",
                supporting = "Herdr TUI, Herdr app (core) or Rex for this connection",
                value = backendMode.displayName,
                options = BackendMode.entries.map { it to it.displayName },
                onSelect = { viewModel.setBackendMode(it) },
            )
            if (settings.transportMode == TransportMode.DIRECT) {
                DaemonUrlTile(
                    savedUrl = settings.directUrl,
                    onApply = { viewModel.setDirectUrl(it) },
                )
            }
            settings.hostProfiles.forEach { profile ->
                ProfileRow(
                    profile = profile,
                    active = profile.id == settings.activeProfileId,
                    onActivate = { viewModel.setActiveProfile(profile.id) },
                    onEdit = { onEditProfile(profile) },
                    onRemove = { viewModel.removeProfile(profile.id) },
                )
            }
            SettingsRow(
                headline = "Add host profile",
                supporting = "SSH host, key, daemon endpoint",
                onClick = onAddProfile,
                trailing = { Icon(Icons.Filled.Add, contentDescription = null) },
            )
            TestConnectionRow(
                testing = testing,
                summary = testSummary(testResult),
                onTest = { viewModel.testConnection() },
            )
            if (daemonUpdate != DaemonUpdateState.Unknown) {
                DaemonUpdateRow(
                    state = daemonUpdate,
                    onCheck = { viewModel.checkDaemonUpdate() },
                    onUpdate = { viewModel.runDaemonUpdate() },
                )
            }
        }
    }
}

/** The daemon's release, and the in-app update when a newer one exists. */
@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
private fun DaemonUpdateRow(
    state: DaemonUpdateState,
    onCheck: () -> Unit,
    onUpdate: () -> Unit,
) {
    val ready = (state as? DaemonUpdateState.Ready)?.update
    val canUpdate = ready != null && ready.updateAvailable && ready.supervised
    SettingsRow(
        headline = "Daemon",
        supporting = when (state) {
            DaemonUpdateState.Unknown, DaemonUpdateState.Checking -> "Checking for updates"
            is DaemonUpdateState.Installing -> "Installing ${state.version ?: "the update"}"
            is DaemonUpdateState.Installed -> "Updated to ${state.version}; the daemon is restarting"
            is DaemonUpdateState.Failed -> state.message.text()
            is DaemonUpdateState.Ready -> {
                val update = state.update
                val current = update.currentVersion ?: "unknown version"
                when {
                    update.updateAvailable && update.supervised -> "$current, ${update.latestVersion} available"
                    update.updateAvailable -> "${update.latestVersion} available; not a restarting systemd service, update with install.sh"
                    update.error != null -> "$current, update check failed"
                    else -> "$current, up to date"
                }
            }
        },
        onClick = if (canUpdate) onUpdate else onCheck,
        trailing = {
            when {
                state is DaemonUpdateState.Checking || state is DaemonUpdateState.Installing ->
                    LoadingIndicator(modifier = Modifier.size(32.dp))
                canUpdate -> TextButton(onClick = onUpdate) { Text("Update") }
                state is DaemonUpdateState.Installed -> Unit
                else -> SettingsValue("Check")
            }
        },
    )
}

/**
 * The URL tile: headline, hint and the field live in one segment — a label and
 * its own input are one thing, not two rows with a divider between them.
 */
@Composable
private fun DaemonUrlTile(
    savedUrl: String,
    onApply: (String) -> Unit,
) {
    var editingUrl by rememberSaveable(savedUrl) { mutableStateOf(savedUrl) }
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainer,
        contentColor = MaterialTheme.colorScheme.onSurface,
        shape = MaterialTheme.shapes.extraSmall,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(start = 16.dp, top = 12.dp, end = 8.dp, bottom = 16.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Column(modifier = Modifier.weight(1f)) {
                    Text("Daemon URL", style = MaterialTheme.typography.bodyLarge)
                    Text(
                        text = "HTTPS origin off-device; use SSH for the plain daemon",
                        style = MaterialTheme.typography.bodyMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                TextButton(onClick = { onApply(editingUrl) }) { Text("Apply") }
            }
            OutlinedTextField(
                value = editingUrl,
                onValueChange = { editingUrl = it },
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(end = 8.dp),
                label = { Text("Daemon URL") },
                singleLine = true,
                shape = MaterialTheme.shapes.medium,
                // Uri disables autocorrect: without it Gboard rewrites
                // "http://127.0.0.1:8765" mid-edit (duplicated port, emoji,
                // phantom chars — verified on emulator).
                keyboardOptions = KeyboardOptions(
                    keyboardType = KeyboardType.Uri,
                    imeAction = ImeAction.Done,
                ),
            )
        }
    }
}

/**
 * A host profile. The tile itself selects the profile (the radio only shows
 * which one is active); edit and remove are the trailing actions.
 */
@Composable
private fun ProfileRow(
    profile: HostProfile,
    active: Boolean,
    onActivate: () -> Unit,
    onEdit: () -> Unit,
    onRemove: () -> Unit,
) {
    SettingsRow(
        headline = profile.label,
        supporting = buildString {
            append(profile.userAtHost)
            append(" · ${profile.backendMode.displayName}")
            append(" · auth: ")
            append(
                when {
                    profile.passwordAlias != null -> "password saved"
                    profile.privateKeyLabel != null -> "key ${profile.privateKeyLabel}"
                    else -> "no credentials"
                },
            )
        },
        selected = active,
        onClick = onActivate,
        leading = { RadioButton(selected = active, onClick = null) },
        trailing = {
            Row(verticalAlignment = Alignment.CenterVertically) {
                TextButton(onClick = onEdit) { Text("Edit") }
                IconButton(onClick = onRemove) {
                    Icon(Icons.Outlined.Delete, contentDescription = "Remove ${profile.label}")
                }
            }
        },
    )
}

@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
private fun TestConnectionRow(
    testing: Boolean,
    summary: String,
    onTest: () -> Unit,
) {
    SettingsRow(
        headline = "Test connection",
        supporting = summary,
        onClick = { if (!testing) onTest() },
        trailing = {
            if (testing) {
                LoadingIndicator(modifier = Modifier.size(32.dp))
            } else {
                SettingsValue("Test")
            }
        },
    )
}
