package dev.herdr.mobile.feature.home

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.ArrowDropDown
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Download
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material3.Button
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.ExperimentalMaterial3ExpressiveApi
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.Icon
import androidx.compose.material3.LoadingIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.herdr.mobile.core.designsystem.ExpressiveStatusGlyph
import dev.herdr.mobile.core.designsystem.HerdrPageGutter
import dev.herdr.mobile.core.designsystem.HerdrTextInset
import dev.herdr.mobile.core.designsystem.ScreenHeader
import dev.herdr.mobile.core.designsystem.rememberElapsedSeconds
import dev.herdr.mobile.core.model.BackendMode
import dev.herdr.mobile.core.model.ConnectionState

/**
 * Title plus one status line. The line is a single slot: either the counts or
 * the link state — state never becomes a second, removable surface above the
 * content.
 *
 * A plain wrapping header rather than a Material large top app bar: the bar
 * reuses its title slot as the collapsed row, so a status line would inflate
 * both rows and clip at large font scales. Home and Settings share
 * [ScreenHeader] so their titles sit on the same line.
 */
@Composable
internal fun HomeHeader(
    workspaceCount: Int,
    tabCount: Int,
    connection: ConnectionState,
    stale: Boolean,
    error: String?,
    onStatusClick: (() -> Unit)?,
    modifier: Modifier = Modifier,
    backend: BackendMode? = null,
    onSelectBackend: ((BackendMode) -> Unit)? = null,
) {
    val busy = connection == ConnectionState.CONNECTING ||
        connection == ConnectionState.RECONNECTING
    val elapsed = rememberElapsedSeconds(busy)
    // A transport retry with no snapshot still reports CONNECTING; once the
    // first dial fails, the error is the truth and the header must say so
    // instead of spinning "Connecting…" forever.
    val failed = connection == ConnectionState.FAILED ||
        (connection == ConnectionState.CONNECTING && error != null)
    val tabs = if (tabCount == 1) "1 active tab" else "$tabCount active tabs"
    val summary = when {
        failed -> connectionProblem(error)
        connection == ConnectionState.CONNECTING -> "Connecting…"
        connection == ConnectionState.RECONNECTING ->
            if (elapsed > 0) "Reconnecting… ${elapsed}s" else "Reconnecting…"
        stale -> "Refreshing…"
        workspaceCount == 0 -> "No workspaces"
        workspaceCount == 1 -> "1 workspace · $tabs"
        else -> "$workspaceCount workspaces · $tabs"
    }
    // The title names the backend and switches it: the same setting as
    // Settings > Backend, one tap away.
    var backendMenu by remember { mutableStateOf(false) }
    val choosable = backend != null && onSelectBackend != null
    ScreenHeader(
        title = backend?.title ?: BackendMode.TUI.title,
        modifier = modifier,
        onTitleClick = if (choosable) ({ backendMenu = true }) else null,
        titleTrailing = if (choosable) {
            {
                Box {
                    Icon(
                        imageVector = Icons.Filled.ArrowDropDown,
                        contentDescription = "Switch backend",
                        tint = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.size(32.dp),
                    )
                    DropdownMenu(expanded = backendMenu, onDismissRequest = { backendMenu = false }) {
                        BackendMode.entries.forEach { mode ->
                            DropdownMenuItem(
                                text = { Text(mode.title) },
                                trailingIcon = if (mode == backend) {
                                    { Icon(Icons.Filled.Check, contentDescription = "Current") }
                                } else {
                                    null
                                },
                                onClick = {
                                    backendMenu = false
                                    onSelectBackend?.invoke(mode)
                                },
                            )
                        }
                    }
                }
            }
        } else {
            null
        },
    ) {
        Row(
            modifier = Modifier
                .padding(top = 2.dp)
                .semantics(mergeDescendants = true) { liveRegion = LiveRegionMode.Polite },
            verticalAlignment = Alignment.CenterVertically,
        ) {
            if (busy && !failed) {
                ExpressiveStatusGlyph(color = MaterialTheme.colorScheme.primary, size = 20.dp)
                Spacer(Modifier.width(8.dp))
            }
            Text(
                text = summary,
                style = MaterialTheme.typography.bodyLarge,
                // The candle light already turns red for a dead link; the text
                // only steps up in emphasis rather than repeating red.
                color = if (failed) {
                    MaterialTheme.colorScheme.onSurface
                } else {
                    MaterialTheme.colorScheme.onSurfaceVariant
                },
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier
                    .weight(1f, fill = false)
                    .then(
                        if (onStatusClick != null) {
                            Modifier.clickable(onClick = onStatusClick)
                        } else {
                            Modifier
                        },
                    ),
            )
        }
    }
}

/**
 * Update action under the header: the verified next version, running
 * `herdr update --handoff` on the daemon host. Absent when up to date or
 * unknown (no "current" state shown).
 */
@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
internal fun HerdrUpdatePill(
    latest: String,
    running: Boolean,
    onUpdate: () -> Unit,
) {
    FilledTonalButton(
        onClick = onUpdate,
        enabled = !running,
        shapes = ButtonDefaults.shapes(),
        contentPadding = PaddingValues(horizontal = 16.dp, vertical = 8.dp),
        modifier = Modifier.padding(start = HerdrPageGutter, bottom = 8.dp),
    ) {
        if (running) {
            LoadingIndicator(modifier = Modifier.size(20.dp))
        } else {
            Icon(Icons.Filled.Download, contentDescription = null, modifier = Modifier.size(18.dp))
        }
        Spacer(Modifier.width(8.dp))
        Text(
            text = if (running) "Updating…" else "Update $latest",
            style = MaterialTheme.typography.labelLarge,
        )
    }
}

/** True when there is no profile to retry yet. */
internal fun isUnconfigured(error: String?): Boolean =
    error?.contains("No host profile", ignoreCase = true) == true

/** "Can't reach 192.168.1.4:8765" when the error names an endpoint. */
private val hostPattern = Regex("""(?:to\s+)(/?[A-Za-z0-9.\-\[\]:]+:\d+)""")

internal fun connectionProblem(error: String?): String {
    if (isUnconfigured(error)) return "No host configured"
    val host = error
        ?.let { hostPattern.find(it)?.groupValues?.getOrNull(1) }
        ?.trimStart('/')
    return if (host.isNullOrEmpty()) "Can't connect" else "Can't reach $host"
}

/** One short cause clause, stripped of transport noise already in the header. */
internal fun connectionDetail(error: String?): String = when {
    error == null -> "The daemon is not reachable."
    isUnconfigured(error) -> "Add a host profile in Settings, then come back."
    error.contains("Connection refused", ignoreCase = true) -> "Connection refused."
    error.contains("timed out", ignoreCase = true) ||
        error.contains("timeout", ignoreCase = true) -> "The host did not answer."
    error.contains("unauthorized", ignoreCase = true) -> "The host rejected the token."
    else -> error
}

/** Page-level message position: under the title, never centred in a void. */
private val PageMessagePadding = PaddingValues(
    start = HerdrPageGutter + HerdrTextInset,
    top = 8.dp,
    end = HerdrPageGutter + HerdrTextInset,
)

/**
 * No snapshot and no link. The header already names the state and endpoint;
 * the body adds only the cause and the action.
 */
@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
internal fun HomeOfflineBody(
    error: String?,
    onRetry: (() -> Unit)?,
    modifier: Modifier = Modifier,
) {
    Column(
        modifier = modifier
            .padding(PageMessagePadding)
            .widthIn(max = 320.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        Text(
            text = connectionDetail(error),
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            maxLines = 3,
            overflow = TextOverflow.Ellipsis,
        )
        if (onRetry != null && !isUnconfigured(error)) {
            Button(onClick = onRetry, shapes = ButtonDefaults.shapes()) {
                Icon(Icons.Filled.Refresh, contentDescription = null, modifier = Modifier.size(18.dp))
                Spacer(Modifier.width(8.dp))
                Text("Retry")
            }
        }
    }
}

@Composable
internal fun HomeEmptyBody(modifier: Modifier = Modifier) {
    Box(modifier = modifier.padding(PageMessagePadding)) {
        Text(
            text = "No workspaces on this Herdr server.",
            style = MaterialTheme.typography.bodyLarge,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}

/**
 * First-load skeleton at the real card geometry (container, corner, padding,
 * chip size), so the first snapshot replaces it without anything moving.
 */
@Composable
internal fun HomeSkeleton(modifier: Modifier = Modifier) {
    val bone = MaterialTheme.colorScheme.surfaceContainerHigh
    Column(
        modifier = modifier.padding(horizontal = HerdrPageGutter, vertical = 8.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        repeat(3) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .clip(MaterialTheme.shapes.largeIncreased)
                    .background(MaterialTheme.colorScheme.surfaceContainer)
                    .padding(16.dp),
                verticalArrangement = Arrangement.spacedBy(14.dp),
            ) {
                Box(
                    modifier = Modifier
                        .fillMaxWidth(0.42f)
                        .height(20.dp)
                        .clip(MaterialTheme.shapes.extraSmall)
                        .background(bone),
                )
                Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    repeat(3) {
                        Box(
                            modifier = Modifier
                                .width(72.dp)
                                .height(32.dp)
                                .clip(MaterialTheme.shapes.medium)
                                .background(bone),
                        )
                    }
                }
            }
        }
    }
}
