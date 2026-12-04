package dev.herdr.mobile.core.designsystem

import androidx.compose.ui.graphics.Color
import dev.herdr.mobile.core.model.AgentStatus
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * Status dots are 10–14 dp and carry meaning on their own, so WCAG's 3:1
 * non-text contrast applies. The light tokens are not the raw Catppuccin Latte
 * values (see [HerdrColorsLight]); this test keeps the dot-only adjustment from
 * regressing when the palette is edited.
 */
class HerdrColorsContrastTest {
    private val lightSurfaces = listOf(
        "page" to Color(0xFFEEF0F4),
        "card" to Color.White,
        "chip" to Color(0xFFE6E9EF),
    )
    private val darkSurfaces = listOf(
        "page" to Color(0xFF181825),
        "card" to Color(0xFF1B1B29),
        "chip" to Color(0xFF26263A),
    )

    @Test
    fun `light status dots meet non-text contrast`() {
        assertDotsMeetContrast(HerdrColorsLight, lightSurfaces)
    }

    @Test
    fun `dark status dots meet non-text contrast`() {
        assertDotsMeetContrast(HerdrColorsDark, darkSurfaces)
    }

    private fun assertDotsMeetContrast(
        colors: HerdrColors,
        surfaces: List<Pair<String, Color>>,
    ) {
        for (status in AgentStatus.entries) {
            val dot = colors.forStatus(status)
            for ((surfaceName, surface) in surfaces) {
                val ratio = contrastRatio(dot, surface)
                assertTrue(
                    "$status on $surfaceName must be >= 3:1, was %.2f:1".format(ratio),
                    ratio >= 3.0,
                )
            }
        }
    }
}
