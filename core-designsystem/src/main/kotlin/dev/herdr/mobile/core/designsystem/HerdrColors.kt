package dev.herdr.mobile.core.designsystem

import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.ReadOnlyComposable
import androidx.compose.ui.graphics.Color
import dev.herdr.mobile.core.model.AgentStatus

/**
 * Semantic Herdr state colours, the only custom token family outside Material.
 *
 * Dark values are the Herdr TUI palette verbatim (`src/app/state.rs`, Catppuccin
 * Mocha): working→yellow, blocked→red, done→teal, idle→green, unknown→overlay0.
 * The Light `working`, `idle` and `unknown` values are darkened from Catppuccin
 * Latte so the 10–14 dp dot reaches WCAG's 3:1 non-text contrast on the light
 * page, card and chip surfaces; the other Light values already pass. These
 * tokens are consumed by `StatusDot`, so the adjustment is dot-only. Everything
 * else defers to `MaterialTheme.colorScheme`.
 */
@Immutable
data class HerdrColors(
    val blocked: Color,
    val working: Color,
    val done: Color,
    val idle: Color,
    val failed: Color,
    val unknown: Color,
    /** True only for the pure-black AMOLED (Midnight) scheme. */
    val amoled: Boolean = false,
    /** Resolved dark/light state, including ThemeMode.SYSTEM. */
    val dark: Boolean = false,
) {
    fun forStatus(status: AgentStatus): Color = when (status) {
        AgentStatus.BLOCKED -> blocked
        AgentStatus.WORKING -> working
        AgentStatus.DONE -> done
        AgentStatus.IDLE -> idle
        AgentStatus.FAILED -> failed
        AgentStatus.UNKNOWN -> unknown
    }
}

internal val HerdrColorsDark = HerdrColors(
    blocked = Color(0xFFF38BA8),
    working = Color(0xFFF9E2AF),
    done = Color(0xFF94E2D5),
    idle = Color(0xFFA6E3A1),
    failed = Color(0xFFEB4765),
    unknown = Color(0xFF6C7086),
)

internal val HerdrColorsLight = HerdrColors(
    blocked = Color(0xFFD20F39),
    // Darkened from Latte #DF8E1D: 2.29:1 on the page, below the 3:1 minimum.
    working = Color(0xFFB26A00),
    done = Color(0xFF179299),
    // Darkened from Latte #40A02B: 2.93:1 on the page and 2.75:1 on a chip.
    idle = Color(0xFF2F7D1F),
    failed = Color(0xFFC4433E),
    // Darkened from Latte overlay0 #9CA0B0: 2.28:1 on the page.
    unknown = Color(0xFF6E7285),
)

/**
 * Very light tonal wash for a surface that belongs to [status]. Used sparingly — a dot does
 * the talking; the wash only groups. Alpha is deliberately small so dynamic colour stays
 * dominant.
 */
fun HerdrColors.tintFor(status: AgentStatus, alpha: Float = 0.08f): Color =
    forStatus(status).copy(alpha = alpha)

/** Content description for a status dot, so TalkBack never reports colour alone. */
fun AgentStatus.contentDescription(): String = when (this) {
    AgentStatus.BLOCKED -> "Blocked, waiting for input"
    AgentStatus.WORKING -> "Working"
    AgentStatus.DONE -> "Done, new results"
    AgentStatus.IDLE -> "Idle"
    AgentStatus.FAILED -> "Failed"
    AgentStatus.UNKNOWN -> "Status unknown"
}

/** Short visible label for a status, shown next to the dot where space allows. */
fun AgentStatus.shortLabel(): String = when (this) {
    AgentStatus.BLOCKED -> "blocked"
    AgentStatus.WORKING -> "working"
    AgentStatus.DONE -> "done"
    AgentStatus.IDLE -> "idle"
    AgentStatus.FAILED -> "failed"
    AgentStatus.UNKNOWN -> "unknown"
}
