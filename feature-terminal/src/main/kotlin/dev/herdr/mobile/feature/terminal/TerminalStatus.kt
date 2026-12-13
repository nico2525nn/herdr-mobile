package dev.herdr.mobile.feature.terminal

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.ExperimentalMaterial3ExpressiveApi
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.animateContentSize
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.scaleIn
import androidx.compose.animation.scaleOut
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Check
import androidx.compose.material3.Icon
import androidx.compose.material3.Surface
import androidx.compose.runtime.Composable
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import kotlinx.coroutines.delay
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.herdr.mobile.core.designsystem.ExpressiveStatusGlyph
import dev.herdr.mobile.core.designsystem.HerdrMonoSmall
import dev.herdr.mobile.core.designsystem.LinkTone
import dev.herdr.mobile.core.designsystem.UiMessage
import dev.herdr.mobile.core.model.ConnectionState

/**
 * What the link pill says while the link or the attachment is degraded:
 * a short [label], the episode's [count] when it is old enough to read, and
 * the [tone] the pill and the candle glow share.
 */
internal data class TerminalLinkStatus(
    val label: String,
    val tone: LinkTone,
    val count: String? = null,
)

/**
 * Elapsed time in the link row: tenths for the first ten seconds (a hiccup is
 * read in fractions), then whole seconds, then minutes. Nothing under half a
 * second, the moment a state is too young to count.
 */
internal fun elapsedLabel(ms: Long): String? = when {
    ms < 500 -> null
    ms < 10_000 -> "${ms / 1_000}.${ms % 1_000 / 100}s"
    ms < 60_000 -> "${ms / 1_000}s"
    else -> "${ms / 60_000}m ${(ms % 60_000 / 1_000).toString().padStart(2, '0')}s"
}

internal fun terminalLinkStatus(
    connection: ConnectionState,
    stale: Boolean,
    failure: UiMessage?,
    detachedReason: String?,
    elapsedMs: Long,
    hasBackend: Boolean,
    stalled: Boolean = false,
): TerminalLinkStatus? {
    if (!hasBackend) return null
    val terminalFailure = failure is UiMessage.AttachFailed ||
        failure is UiMessage.ReconnectTimedOut ||
        failure is UiMessage.StreamChanged
    // A live link with an authoritative attach failure is rendered by the
    // failure block; adding the row would duplicate the same state.
    if (connection == ConnectionState.CONNECTED && terminalFailure) return null
    val count = elapsedLabel(elapsedMs)
    val (label, counted) = when {
        connection == ConnectionState.FAILED -> "Link down" to false
        connection == ConnectionState.RECONNECTING -> "Reconnecting" to true
        connection == ConnectionState.CONNECTING -> "Connecting" to false
        // Input went unanswered (a ping included) for half a second or more.
        stalled -> "No response" to true
        stale -> "Refreshing" to false
        detachedReason != null ->
            (if (detachedReason == "lagged_resync") "Resyncing" else "Reattaching") to false
        else -> return null
    }
    val tone = when {
        connection == ConnectionState.FAILED -> LinkTone.ERROR
        stale -> LinkTone.WARNING
        else -> LinkTone.BUSY
    }
    return TerminalLinkStatus(label, tone, count.takeIf { counted })
}

internal val NotStalled: kotlinx.coroutines.flow.StateFlow<Long?> =
    kotlinx.coroutines.flow.MutableStateFlow<Long?>(null)

/**
 * Milliseconds in the current degraded episode, ticking every 100 ms while
 * [active]. The episode starts at [startedAt] when known (a stall is dated
 * from the unanswered input), else when it turned active; it resets when it
 * ends, so the row never carries a stale count.
 */
@Composable
internal fun rememberEpisodeMillis(active: Boolean, startedAt: Long?): Long {
    var elapsed by remember { mutableLongStateOf(0L) }
    var origin by remember { mutableStateOf<Long?>(null) }
    if (!active) {
        origin = null
    } else if (origin == null || (startedAt != null && startedAt < origin!!)) {
        origin = startedAt ?: System.currentTimeMillis()
    }
    LaunchedEffect(active) {
        if (!active) {
            elapsed = 0L
            return@LaunchedEffect
        }
        while (true) {
            elapsed = System.currentTimeMillis() - (origin ?: System.currentTimeMillis())
            delay(100)
        }
    }
    return elapsed
}

/**
 * The link pill: floats over the top of the live terminal (nothing is
 * resized or frozen) while the link or the attachment is degraded. An M3
 * Expressive pill that springs in, crossfades its label, keeps its count in
 * tabular mono, and on recovery turns into a check and "Back" for a moment
 * before it leaves, so a hiccup ends with an answer instead of a vanishing
 * spinner.
 */
@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
internal fun TerminalLinkPill(
    status: TerminalLinkStatus?,
    modifier: Modifier = Modifier,
) {
    var shown by remember { mutableStateOf<TerminalLinkStatus?>(null) }
    var back by remember { mutableStateOf(false) }
    LaunchedEffect(status) {
        if (status != null) {
            back = false
            shown = status
        } else if (shown != null && !back) {
            back = true
            delay(BACK_MS)
            shown = null
            back = false
        }
    }
    val motion = MaterialTheme.motionScheme
    AnimatedVisibility(
        visible = shown != null,
        modifier = modifier,
        enter = fadeIn(motion.fastEffectsSpec()) +
            scaleIn(motion.fastSpatialSpec(), initialScale = 0.8f) +
            slideInVertically(motion.fastSpatialSpec()) { -it / 2 },
        exit = fadeOut(motion.fastEffectsSpec()) + scaleOut(motion.fastSpatialSpec(), targetScale = 0.9f),
    ) {
        val current = shown ?: return@AnimatedVisibility
        val colors = MaterialTheme.colorScheme
        Surface(
            shape = CircleShape,
            color = colors.surfaceContainerHigh,
            contentColor = colors.onSurface,
            tonalElevation = 3.dp,
            shadowElevation = 6.dp,
        ) {
            Row(
                modifier = Modifier
                    .animateContentSize(motion.defaultSpatialSpec())
                    .heightIn(min = 36.dp)
                    .padding(start = 10.dp, end = 16.dp)
                    .semantics(mergeDescendants = true) {
                        liveRegion = LiveRegionMode.Polite
                        contentDescription = if (back) "Connection back" else current.label
                    },
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Box(Modifier.size(20.dp), contentAlignment = Alignment.Center) {
                    when {
                        back -> Icon(
                            Icons.Filled.Check,
                            contentDescription = null,
                            tint = colors.primary,
                            modifier = Modifier.size(18.dp),
                        )
                        current.tone == LinkTone.ERROR -> Box(
                            Modifier.size(8.dp).background(colors.error, CircleShape),
                        )
                        current.tone == LinkTone.WARNING -> Box(
                            Modifier.size(8.dp).background(colors.tertiary, CircleShape),
                        )
                        else -> ExpressiveStatusGlyph(color = colors.primary, size = 20.dp)
                    }
                }
                Spacer(Modifier.width(8.dp))
                AnimatedContent(
                    targetState = if (back) "Back" else current.label,
                    transitionSpec = { fadeIn(motion.fastEffectsSpec()) togetherWith fadeOut(motion.fastEffectsSpec()) },
                    label = "link label",
                ) { label ->
                    Text(label, style = MaterialTheme.typography.labelLarge, maxLines = 1)
                }
                val count = current.count
                if (count != null) {
                    Spacer(Modifier.width(8.dp))
                    Text(
                        text = count,
                        style = HerdrMonoSmall.copy(fontFeatureSettings = "tnum"),
                        color = colors.onSurfaceVariant,
                        maxLines = 1,
                        modifier = Modifier.clearAndSetSemantics {},
                    )
                }
            }
        }
    }
}

/** How long the pill says "Back" after the link recovers. */
private const val BACK_MS = 900L

/**
 * The region between the rails and the input panel when no terminal is
 * attached. First load is a single left-aligned mono line in the text column,
 * not a spinner or an illustrated centrepiece.
 */
@Composable
internal fun TerminalPlaceholder(
    connection: ConnectionState,
    hasTarget: Boolean,
    label: String?,
    error: String?,
    failure: UiMessage?,
    onRetry: (() -> Unit)?,
    onBack: () -> Unit,
) {
    val failureCopy = failureCopy(failure)
    when {
        failureCopy != null -> TerminalFailure(
            title = failureCopy.first,
            detail = failureCopy.second,
            onRetry = onRetry,
            onBack = onBack,
        )
        connection == ConnectionState.FAILED -> TerminalFailure(
            title = "Can't connect",
            detail = error,
            onRetry = onRetry,
            onBack = onBack,
        )
        !hasTarget -> MonoLine("No pane selected")
        else -> MonoLine(
            when (connection) {
                ConnectionState.CONNECTING ->
                    if (label != null) "Connecting to $label…" else "Connecting…"
                ConnectionState.RECONNECTING -> "Reconnecting…"
                ConnectionState.STALE -> "Refreshing…"
                else -> if (label != null) "Opening $label…" else "Opening terminal…"
            },
        )
    }
}

@Composable
internal fun TerminalErrorBody(
    message: String,
    onRetry: (() -> Unit)?,
    onBack: (() -> Unit)?,
    title: String = "Can't attach",
) {
    TerminalFailure(
        title = title,
        detail = message,
        onRetry = onRetry,
        onBack = onBack,
    )
}

private fun failureCopy(failure: UiMessage?): Pair<String, String?>? = when (failure) {
    is UiMessage.AttachFailed -> "Can't attach" to failure.detail
    is UiMessage.ReconnectTimedOut -> "Reconnect timed out" to "The daemon did not answer."
    is UiMessage.StreamChanged -> "Connection changed" to "The terminal stream was replaced."
    else -> null
}

@Composable
private fun MonoLine(text: String) {
    Box(modifier = Modifier.fillMaxSize(), contentAlignment = Alignment.TopStart) {
        Text(
            text = text,
            modifier = Modifier.padding(start = 16.dp, top = 16.dp),
            style = HerdrMonoSmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

/**
 * Attach failure is the only state allowed to replace terminal content.
 * Left-aligned and narrow; cause in one clause; actions side by side.
 */
@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
private fun TerminalFailure(
    title: String,
    detail: String?,
    onRetry: (() -> Unit)?,
    onBack: (() -> Unit)?,
) {
    Box(
        modifier = Modifier
            .fillMaxSize()
            .padding(start = 24.dp, top = 28.dp, end = 24.dp),
        contentAlignment = Alignment.TopStart,
    ) {
        Column(
            modifier = Modifier.widthIn(max = 300.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(text = title, style = MaterialTheme.typography.titleMedium)
            if (detail != null) {
                Text(
                    text = detail,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                if (onRetry != null) {
                    Button(onClick = onRetry, shapes = ButtonDefaults.shapes()) {
                        Text("Retry")
                    }
                }
                if (onBack != null) {
                    TextButton(onClick = onBack) {
                        Text("Back to tabs")
                    }
                }
            }
        }
    }
}
