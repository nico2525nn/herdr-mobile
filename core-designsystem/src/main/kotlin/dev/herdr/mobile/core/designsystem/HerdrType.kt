package dev.herdr.mobile.core.designsystem

import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.ExperimentalMaterial3ExpressiveApi
import androidx.compose.material3.Shapes
import androidx.compose.material3.Typography
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

private val Base = Typography()

/**
 * Herdr type scale: Material's, made quieter at the top and denser in the middle.
 *
 * - Page titles use [Typography.headlineLarge] (32sp regular), not displaySmall —
 *   the title names the screen, it does not decorate it.
 * - Card titles use [Typography.titleLarge] at 20sp medium.
 * - Anything the terminal owns (paths, key caps, link state) uses [HerdrMono*]
 *   so it reads as terminal text next to the UI text.
 */
internal val HerdrTypography = Base.copy(
    headlineLarge = Base.headlineLarge.copy(
        fontSize = 32.sp,
        lineHeight = 40.sp,
        fontWeight = FontWeight.Normal,
        letterSpacing = (-0.25).sp,
    ),
    titleLarge = Base.titleLarge.copy(
        fontSize = 20.sp,
        lineHeight = 26.sp,
        fontWeight = FontWeight.Medium,
    ),
    labelLarge = Base.labelLarge.copy(letterSpacing = 0.1.sp),
)

/** Terminal-owned text in UI chrome: paths, link state, placeholders. */
val HerdrMonoSmall: TextStyle = Base.bodySmall.copy(
    fontFamily = FontFamily.Monospace,
    fontSize = 12.sp,
    lineHeight = 16.sp,
    letterSpacing = 0.sp,
)

/** Key-cap labels on the extra-keys panel. */
val HerdrMonoLabel: TextStyle = Base.labelLarge.copy(
    fontFamily = FontFamily.Monospace,
    fontWeight = FontWeight.Medium,
    fontSize = 13.sp,
    letterSpacing = 0.sp,
)

/**
 * The M3 Expressive corner scale (4/8/12/16/20/28/32/48). Roles in Herdr:
 * workspace cards, settings groups and the input tray use `largeIncreased`;
 * segmented rows use `extraSmall` inside their group; chips and key caps use
 * `small` at rest and morph on press/selection; dialogs keep `extraLarge`.
 */
@OptIn(ExperimentalMaterial3ExpressiveApi::class)
internal val HerdrShapes = Shapes(
    extraSmall = RoundedCornerShape(4.dp),
    small = RoundedCornerShape(8.dp),
    medium = RoundedCornerShape(12.dp),
    large = RoundedCornerShape(16.dp),
    largeIncreased = RoundedCornerShape(20.dp),
    extraLarge = RoundedCornerShape(28.dp),
    extraLargeIncreased = RoundedCornerShape(32.dp),
    extraExtraLarge = RoundedCornerShape(48.dp),
)

/** Distance from the screen edge to content that sits outside a container. */
val HerdrPageGutter = 16.dp

/** Extra optical inset for page-level text (titles, section labels). */
val HerdrTextInset = 4.dp
