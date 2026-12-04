package dev.herdr.mobile.core.designsystem

import androidx.compose.material3.ColorScheme
import androidx.compose.ui.graphics.Color
import dev.herdr.mobile.core.model.AgentStatus
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * Contrast against the real Herdr schemes (not hand-copied surfaces), for the
 * three fixed themes. Covers what Home draws on its page, cards and chips:
 * status dots (3:1, non-text), the drag handle and secondary text, both
 * `onSurfaceVariant` (4.5:1, so the handle's 3:1 is met with margin).
 *
 * Home no longer dims a stale list, so these are the ratios users see while
 * reconnecting too.
 */
class HerdrSchemeContrastTest {
    private val themes = listOf(
        Triple("Dark", HerdrDarkScheme, HerdrColorsDark),
        Triple("Light", HerdrLightScheme, HerdrColorsLight),
        Triple("Midnight", HerdrMidnightScheme, HerdrColorsDark),
    )

    private fun ColorScheme.homeSurfaces(): List<Pair<String, Color>> = listOf(
        "background" to background,
        "surfaceContainer (card)" to surfaceContainer,
        "surfaceContainerHigh (chip)" to surfaceContainerHigh,
    )

    @Test
    fun `status dots meet non-text contrast on every home surface`() {
        for ((theme, scheme, dots) in themes) {
            for (status in AgentStatus.entries) {
                for ((name, surface) in scheme.homeSurfaces()) {
                    assertAtLeast(3.0, dots.forStatus(status), surface, "$theme $status dot on $name")
                }
            }
        }
    }

    @Test
    fun `drag handle and secondary text use onSurfaceVariant with text contrast`() {
        for ((theme, scheme, _) in themes) {
            for ((name, surface) in scheme.homeSurfaces()) {
                assertAtLeast(4.5, scheme.onSurfaceVariant, surface, "$theme onSurfaceVariant on $name")
            }
        }
    }

    private fun assertAtLeast(min: Double, fg: Color, bg: Color, what: String) {
        val ratio = contrastRatio(fg, bg)
        assertTrue("$what must be >= $min:1, was %.2f:1".format(ratio), ratio >= min)
    }
}
