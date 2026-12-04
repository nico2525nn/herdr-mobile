package dev.herdr.mobile.core.designsystem

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.ExperimentalMaterial3ExpressiveApi
import androidx.compose.material3.ListItemColors
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.ListItemShapes
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.SegmentedListItem
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp

/**
 * M3 Expressive segmented groups for Settings.
 *
 * A section is a label plus a column of [SettingsRow] tiles separated by 2dp
 * of page colour. The group is clipped to `largeIncreased`, each tile has the
 * `extraSmall` corner, so the first and last tiles get the large outer corners
 * and the inner joins stay tight — the segmented look without each row having
 * to know its index (several rows are conditional). Dividers are gone: the gap
 * is the divider.
 */
@Composable
fun SettingsSection(
    title: String,
    modifier: Modifier = Modifier,
    content: @Composable () -> Unit,
) {
    Column(modifier = modifier.fillMaxWidth().padding(horizontal = HerdrPageGutter)) {
        // Section labels share the page-title inset (gutter + 4dp), so every
        // left edge outside a container lines up with the screen title.
        Text(
            text = title,
            style = MaterialTheme.typography.labelLarge,
            color = MaterialTheme.colorScheme.primary,
            modifier = Modifier
                .padding(start = HerdrTextInset, end = HerdrTextInset, top = 20.dp, bottom = 8.dp)
                .semantics { heading() },
        )
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .clip(MaterialTheme.shapes.largeIncreased),
            verticalArrangement = Arrangement.spacedBy(2.dp),
            content = { content() },
        )
    }
}

/**
 * Tile shapes: tight joins at rest, a rounder press. Only a real selection (the
 * active host profile) gets the selected shape; a switch that is on is not
 * "selected" and must not look like it.
 */
@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
private fun rowShapes(showSelection: Boolean = false): ListItemShapes = ListItemDefaults.shapes(
    shape = MaterialTheme.shapes.extraSmall,
    selectedShape = if (showSelection) MaterialTheme.shapes.large else MaterialTheme.shapes.extraSmall,
    pressedShape = MaterialTheme.shapes.large,
)

@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
private fun rowColors(showSelection: Boolean = false): ListItemColors = ListItemDefaults.segmentedColors(
    containerColor = MaterialTheme.colorScheme.surfaceContainer,
    selectedContainerColor = if (showSelection) {
        MaterialTheme.colorScheme.secondaryContainer
    } else {
        MaterialTheme.colorScheme.surfaceContainer
    },
)

/**
 * One tile. With [onClick] the whole tile is the target (an enum value, a
 * cycle) and [trailing] shows the current value; without it the tile is
 * static and the trailing control owns the interaction.
 */
@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
fun SettingsRow(
    headline: String,
    modifier: Modifier = Modifier,
    supporting: String? = null,
    trailing: (@Composable () -> Unit)? = null,
    leading: (@Composable () -> Unit)? = null,
    onClick: (() -> Unit)? = null,
    selected: Boolean? = null,
) {
    val supportingContent: (@Composable () -> Unit)? = supporting?.let { { Text(it) } }
    when {
        selected != null && onClick != null -> SegmentedListItem(
            selected = selected,
            onClick = onClick,
            shapes = rowShapes(showSelection = true),
            modifier = modifier.fillMaxWidth(),
            leadingContent = leading,
            trailingContent = trailing,
            supportingContent = supportingContent,
            verticalAlignment = Alignment.CenterVertically,
            colors = rowColors(showSelection = true),
            content = { Text(headline) },
        )
        onClick != null -> SegmentedListItem(
            onClick = onClick,
            shapes = rowShapes(),
            modifier = modifier.fillMaxWidth(),
            leadingContent = leading,
            trailingContent = trailing,
            supportingContent = supportingContent,
            verticalAlignment = Alignment.CenterVertically,
            colors = rowColors(),
            content = { Text(headline) },
        )
        else -> SegmentedListItem(
            shapes = rowShapes(),
            modifier = modifier.fillMaxWidth(),
            leadingContent = leading,
            trailingContent = trailing,
            supportingContent = supportingContent,
            verticalAlignment = Alignment.CenterVertically,
            colors = rowColors(),
            content = { Text(headline) },
        )
    }
}

/**
 * A switch tile. The whole tile toggles (one target, one TalkBack node that
 * reads the headline with its on/off state); the switch is its indicator.
 */
@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
fun SettingsSwitchRow(
    headline: String,
    checked: Boolean,
    onCheckedChange: (Boolean) -> Unit,
    modifier: Modifier = Modifier,
    supporting: String? = null,
) {
    SegmentedListItem(
        checked = checked,
        onCheckedChange = onCheckedChange,
        shapes = rowShapes(),
        // A switch, not a checkbox: TalkBack says "switch, on".
        modifier = modifier
            .fillMaxWidth()
            .semantics { role = Role.Switch },
        trailingContent = { Switch(checked = checked, onCheckedChange = null) },
        supportingContent = supporting?.let { { Text(it) } },
        verticalAlignment = Alignment.CenterVertically,
        colors = rowColors(),
        content = { Text(headline) },
    )
}

/** Value shown at the end of a tappable tile (enum choice, size). */
@Composable
fun SettingsValue(text: String) {
    Text(
        text = text,
        style = MaterialTheme.typography.labelLarge,
        color = MaterialTheme.colorScheme.primary,
    )
}
