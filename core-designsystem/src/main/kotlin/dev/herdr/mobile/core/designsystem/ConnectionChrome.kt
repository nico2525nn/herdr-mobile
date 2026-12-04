package dev.herdr.mobile.core.designsystem

import androidx.compose.foundation.layout.size
import androidx.compose.material3.ExperimentalMaterial3ExpressiveApi
import androidx.compose.material3.LoadingIndicator
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay

/** Semantic link state used by the candle light and the terminal status row. */
enum class LinkTone { NONE, BUSY, WARNING, ERROR }

/**
 * The busy glyph for link state: Material 3 Expressive's [LoadingIndicator]
 * (a polygon that morphs while it turns), at inline size. Replaces a hand-built
 * morph that imitated the same thing.
 */
@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
fun ExpressiveStatusGlyph(
    color: Color,
    size: Dp,
    modifier: Modifier = Modifier,
) {
    LoadingIndicator(
        color = color,
        modifier = modifier.size(size),
    )
}

/**
 * Seconds spent in the current connecting/reconnecting episode. Resets when
 * [active] turns false, so the header never accumulates a stale counter.
 */
@Composable
fun rememberElapsedSeconds(active: Boolean): Long {
    var elapsed by remember { mutableLongStateOf(0L) }
    LaunchedEffect(active) {
        if (!active) {
            elapsed = 0L
            return@LaunchedEffect
        }
        val startedAt = System.currentTimeMillis()
        while (true) {
            elapsed = (System.currentTimeMillis() - startedAt) / 1_000L
            delay(1_000L)
        }
    }
    return elapsed
}
