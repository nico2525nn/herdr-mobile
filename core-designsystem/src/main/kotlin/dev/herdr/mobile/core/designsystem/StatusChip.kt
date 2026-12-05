package dev.herdr.mobile.core.designsystem

import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.animateDpAsState
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.LocalIndication
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.PressInteraction
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.ExperimentalMaterial3ExpressiveApi
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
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
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.onLongClick
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.herdr.mobile.core.model.AgentStatus

/**
 * A tappable status-labelled pill: dot, short label, optional trailing slot.
 *
 * Used for workspace/tab/pane chips in Terminal and tab chips on Home. The `+`
 * slot is deliberately *not* a chip — it carries no state.
 *
 * Shape follows the M3 Expressive small square button (Material3 1.5.0
 * `ButtonSmallTokens`): `medium` (12dp) at rest, `small` (8dp) while pressed,
 * and a full pill when selected — the same rest/press/selected language as the
 * terminal key caps, driven by the theme's motion scheme. 12dp also nests
 * inside the 20dp (`largeIncreased`) card and tray corners. The pill radius is
 * measured, so font scaling keeps it fully rounded. Visual height starts at
 * 32dp; callers widen the hit area with padding, so rail geometry never shifts
 * under selection.
 */
@OptIn(ExperimentalFoundationApi::class, ExperimentalMaterial3ExpressiveApi::class)
@Composable
fun StatusChip(
    label: String,
    status: AgentStatus,
    selected: Boolean,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
    onLongClick: ((Offset) -> Unit)? = null,
    /** TalkBack/switch-access path for a menu whose pointer path is a reorder gesture. */
    onMenuAction: (() -> Unit)? = null,
    trailing: (@Composable () -> Unit)? = null,
    /**
     * Fill of an unselected chip. Home chips sit on a card and keep a quiet
     * fill; terminal rails pass [Color.Transparent] so only the selection
     * carries a surface and the rail reads as a line of labels.
     */
    unselectedContainer: Color = Color.Unspecified,
    /**
     * Fill of a selected chip. Rails pass [Color.Transparent] because a shared
     * [railIndicator] pill slides behind the selection instead.
     */
    selectedContainer: Color = Color.Unspecified,
) {
    val colors = MaterialTheme.colorScheme
    val container = when {
        selected && selectedContainer != Color.Unspecified -> selectedContainer
        selected -> colors.secondaryContainer
        unselectedContainer != Color.Unspecified -> unselectedContainer
        else -> colors.surfaceContainerHigh
    }
    // The label colour cross-fades with the pill's arrival instead of
    // snapping on the tap frame.
    val content by animateColorAsState(
        targetValue = if (selected) colors.onSecondaryContainer else colors.onSurfaceVariant,
        animationSpec = MaterialTheme.motionScheme.fastEffectsSpec(),
        label = "status-chip-content",
    )

    val interactions = remember { MutableInteractionSource() }
    val pressed by interactions.collectIsPressedAsState()
    // combinedClickable has no press-offset overload: the interaction source
    // carries the latest press point for menu anchoring.
    var pressPoint by remember { mutableStateOf(Offset.Zero) }
    LaunchedEffect(interactions) {
        interactions.interactions.collect { interaction ->
            if (interaction is PressInteraction.Press) pressPoint = interaction.pressPosition
        }
    }

    var heightPx by remember { mutableIntStateOf(0) }
    val pill = with(LocalDensity.current) { if (heightPx > 0) (heightPx / 2f).toDp() else 16.dp }
    val corner by animateDpAsState(
        targetValue = when {
            pressed -> ChipPressedCorner
            selected -> pill
            else -> ChipRestCorner
        },
        animationSpec = MaterialTheme.motionScheme.fastSpatialSpec(),
        label = "status-chip-shape",
    )
    val shape = RoundedCornerShape(corner)

    val interaction = if (onLongClick != null) {
        Modifier
            .combinedClickable(
                enabled = enabled,
                role = Role.Tab,
                onClickLabel = label,
                onLongClickLabel = "$label actions",
                interactionSource = interactions,
                indication = LocalIndication.current,
                onLongClick = { onLongClick(pressPoint) },
                onClick = onClick,
            )
            .semantics { this.selected = selected }
    } else {
        Modifier.selectable(
            selected = selected,
            enabled = enabled,
            role = Role.Tab,
            interactionSource = interactions,
            indication = LocalIndication.current,
            onClick = onClick,
        )
    }

    Surface(
        modifier = modifier
            .onSizeChanged { heightPx = it.height }
            .heightIn(min = 32.dp)
            .clip(shape)
            .then(interaction)
            .semantics {
                // The visible label is the node's text (merged from the Row
                // below), so it is NOT repeated as a contentDescription —
                // TalkBack would read it twice. The state goes in
                // stateDescription, spoken right after the text:
                // "1 · codex, Working". It is the one path that runs for both
                // `selectable` and the long-press chip, so the `selected`
                // property is not set again here.
                if (onMenuAction != null) {
                    // The pointer long-press stays empty so the reorder
                    // detector owns the gesture; accessibility still gets the
                    // real menu as the standard long-click and as an action.
                    onLongClick(label = "Actions") {
                        onMenuAction()
                        true
                    }
                    customActions = listOf(
                        CustomAccessibilityAction(label = "Actions") {
                            onMenuAction()
                            true
                        },
                    )
                }
                stateDescription = if (selected) {
                    "${status.contentDescription()}, selected"
                } else {
                    status.contentDescription()
                }
            },
        shape = shape,
        color = container,
        contentColor = content,
    ) {
        Row(
            modifier = Modifier.padding(start = 10.dp, end = 12.dp, top = 6.dp, bottom = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            StatusDot(status = status, diameter = 10.dp, describe = false)
            Text(
                text = label,
                // Emphasized type marks the selection on top of the fill, so
                // it never rests on colour alone.
                style = if (selected) {
                    MaterialTheme.typography.labelLargeEmphasized
                } else {
                    MaterialTheme.typography.labelLarge
                },
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            trailing?.invoke()
        }
    }
}

/** `shapes.medium` / `shapes.small` as Dp, so the corner can animate. */
private val ChipRestCorner = 12.dp
private val ChipPressedCorner = 8.dp

/**
 * The Home variant: every tab is a peer, so there is no selected state at all.
 * The only differentiator is the dot. Optional [subtitle] (harness names)
 * follows the label — "1 · codex".
 */
@Composable
fun PeerTabChip(
    label: String,
    status: AgentStatus,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    subtitle: String? = null,
    onLongClick: ((Offset) -> Unit)? = null,
) {
    StatusChip(
        label = if (subtitle != null) "$label · $subtitle" else label,
        status = status,
        selected = false,
        onClick = onClick,
        modifier = modifier,
        onLongClick = onLongClick,
    )
}
