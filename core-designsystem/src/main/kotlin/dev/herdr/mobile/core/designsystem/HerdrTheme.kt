package dev.herdr.mobile.core.designsystem

import android.os.Build
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.ColorScheme
import androidx.compose.material3.ExperimentalMaterial3ExpressiveApi
import androidx.compose.material3.MaterialExpressiveTheme
import androidx.compose.material3.MotionScheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.dynamicDarkColorScheme
import androidx.compose.material3.dynamicLightColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.remember
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.compositeOver
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.platform.LocalContext
import dev.herdr.mobile.core.model.ThemeMode

private val LocalHerdrColors = staticCompositionLocalOf { HerdrColorsDark }

/*
 * Herdr's own palette.
 *
 * The status colours are the Herdr TUI palette (Catppuccin Mocha / Latte), so the
 * neutral ramp and the accent come from the same family. Before this the app ran
 * the Material baseline (purple-tinted neutrals, #D0BCFF accent) under Catppuccin
 * status dots, which is where the "slightly off" colour feeling came from.
 *
 * One accent only — lavender. It is the one Catppuccin hue that no status uses
 * (yellow/red/teal/green/grey are taken), so selection never reads as a state.
 */

// Mocha: crust 11111B · mantle 181825 · base 1E1E2E · surface0 313244 · surface1 45475A
internal val HerdrDarkScheme = darkColorScheme(
    primary = Color(0xFFB4BEFE),
    onPrimary = Color(0xFF11111B),
    primaryContainer = Color(0xFF363A5C),
    onPrimaryContainer = Color(0xFFDDE1FF),
    inversePrimary = Color(0xFF3F51C7),
    secondary = Color(0xFFBAC2DE),
    onSecondary = Color(0xFF11111B),
    secondaryContainer = Color(0xFF2E3150),
    onSecondaryContainer = Color(0xFFCDD6F4),
    tertiary = Color(0xFFCBA6F7),
    onTertiary = Color(0xFF11111B),
    tertiaryContainer = Color(0xFF3E3454),
    onTertiaryContainer = Color(0xFFEBDDFF),
    background = Color(0xFF181825),
    onBackground = Color(0xFFCDD6F4),
    surface = Color(0xFF181825),
    onSurface = Color(0xFFCDD6F4),
    surfaceVariant = Color(0xFF313244),
    onSurfaceVariant = Color(0xFFA6ADC8),
    surfaceTint = Color(0xFFB4BEFE),
    inverseSurface = Color(0xFFCDD6F4),
    inverseOnSurface = Color(0xFF1E1E2E),
    error = Color(0xFFF38BA8),
    onError = Color(0xFF11111B),
    errorContainer = Color(0xFF4F2433),
    onErrorContainer = Color(0xFFFFD9E1),
    outline = Color(0xFF6C7086),
    outlineVariant = Color(0xFF34364A),
    scrim = Color.Black,
    surfaceBright = Color(0xFF313244),
    surfaceDim = Color(0xFF181825),
    surfaceContainerLowest = Color(0xFF11111B),
    surfaceContainerLow = Color(0xFF1B1B29),
    surfaceContainer = Color(0xFF1E1E2E),
    surfaceContainerHigh = Color(0xFF26263A),
    surfaceContainerHighest = Color(0xFF313244),
)

// Latte: base EFF1F5 · mantle E6E9EF · crust DCE0E8 · text 4C4F69. Cards sit
// lighter than the page so the list reads as paper, not as grey wells.
internal val HerdrLightScheme = lightColorScheme(
    primary = Color(0xFF3F51C7),
    onPrimary = Color.White,
    primaryContainer = Color(0xFFDCE0FF),
    onPrimaryContainer = Color(0xFF1E2A78),
    inversePrimary = Color(0xFFB4BEFE),
    secondary = Color(0xFF5C5F77),
    onSecondary = Color.White,
    secondaryContainer = Color(0xFFDDE1F6),
    onSecondaryContainer = Color(0xFF4C4F69),
    tertiary = Color(0xFF8839EF),
    onTertiary = Color.White,
    tertiaryContainer = Color(0xFFEBDDFF),
    onTertiaryContainer = Color(0xFF3B1470),
    background = Color(0xFFEEF0F4),
    onBackground = Color(0xFF4C4F69),
    surface = Color(0xFFEEF0F4),
    onSurface = Color(0xFF4C4F69),
    surfaceVariant = Color(0xFFDCE0E8),
    onSurfaceVariant = Color(0xFF5C5F77),
    surfaceTint = Color(0xFF3F51C7),
    inverseSurface = Color(0xFF4C4F69),
    inverseOnSurface = Color(0xFFEFF1F5),
    error = Color(0xFFD20F39),
    onError = Color.White,
    errorContainer = Color(0xFFFFD9DE),
    onErrorContainer = Color(0xFF5C0018),
    outline = Color(0xFF8C8FA1),
    outlineVariant = Color(0xFFD5D8E1),
    scrim = Color.Black,
    surfaceBright = Color(0xFFFFFFFF),
    surfaceDim = Color(0xFFDCE0E8),
    surfaceContainerLowest = Color(0xFFFFFFFF),
    surfaceContainerLow = Color(0xFFF4F5F8),
    surfaceContainer = Color(0xFFF9FAFC),
    surfaceContainerHigh = Color(0xFFE6E9EF),
    surfaceContainerHighest = Color(0xFFDCE0E8),
)

/**
 * Pure-black AMOLED scheme. The page (background/surface, i.e. most pixels) is
 * #000000. Containers — cards, segmented settings rows, menus, dialogs — sit
 * one near-black step above it (#0D0E13…#1D1E29) instead of being black with a
 * hairline: M3 Expressive groups by fill and spacing, and a black tile on a
 * black page cannot be grouped at all. Material's elevation tint stays off.
 */
internal val HerdrMidnightScheme = darkColorScheme(
    primary = Color(0xFFB4BEFE),
    onPrimary = Color(0xFF11111B),
    primaryContainer = Color(0xFF242845),
    onPrimaryContainer = Color(0xFFDDE1FF),
    inversePrimary = Color(0xFF3F51C7),
    secondary = Color(0xFFBAC2DE),
    onSecondary = Color(0xFF11111B),
    secondaryContainer = Color(0xFF1D2036),
    onSecondaryContainer = Color(0xFFE2E6F7),
    tertiary = Color(0xFFCBA6F7),
    onTertiary = Color(0xFF11111B),
    tertiaryContainer = Color.Black,
    onTertiaryContainer = Color(0xFFE2E6F7),
    background = Color.Black,
    onBackground = Color(0xFFE2E6F7),
    surface = Color.Black,
    onSurface = Color(0xFFE2E6F7),
    surfaceVariant = Color.Black,
    onSurfaceVariant = Color(0xFF9399B2),
    surfaceTint = Color.Black,
    inverseSurface = Color(0xFFE2E6F7),
    inverseOnSurface = Color.Black,
    error = Color(0xFFF38BA8),
    onError = Color(0xFF11111B),
    errorContainer = Color.Black,
    onErrorContainer = Color(0xFFFFD9E1),
    outline = Color(0xFF45475A),
    outlineVariant = Color(0xFF24252F),
    scrim = Color.Black,
    surfaceBright = Color(0xFF1D1E29),
    surfaceDim = Color.Black,
    surfaceContainerLowest = Color.Black,
    surfaceContainerLow = Color.Black,
    surfaceContainer = Color(0xFF0D0E13),
    surfaceContainerHigh = Color(0xFF15161E),
    surfaceContainerHighest = Color(0xFF1D1E29),
)

/** The semantic token family, resolved for the current light/dark theme. */
val HerdrTheme: HerdrColors
    @Composable
    get() = LocalHerdrColors.current

/**
 * App theme. Herdr palette by default, wallpaper colour when Dynamic color is on,
 * Herdr type scale and shapes always, and the Herdr status family on the side.
 * Terminal content styling is deliberately not here — see `:terminal-ghostty`,
 * which takes `TerminalColorScheme` directly; the terminal *chrome* uses
 * [HerdrChromeTheme].
 */
@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
fun HerdrMobileTheme(
    themeMode: ThemeMode = ThemeMode.SYSTEM,
    dynamicColor: Boolean = true,
    content: @Composable () -> Unit,
) {
    val dark = when (themeMode) {
        ThemeMode.DARK -> true
        ThemeMode.LIGHT -> false
        ThemeMode.MIDNIGHT -> true
        ThemeMode.SYSTEM -> isSystemInDarkTheme()
    }
    val useDynamic = dynamicColor && themeMode != ThemeMode.MIDNIGHT &&
        Build.VERSION.SDK_INT >= Build.VERSION_CODES.S
    val colorScheme = when {
        themeMode == ThemeMode.MIDNIGHT -> HerdrMidnightScheme
        useDynamic && dark -> dynamicDarkColorScheme(LocalContext.current)
        useDynamic -> dynamicLightColorScheme(LocalContext.current)
        dark -> HerdrDarkScheme
        else -> HerdrLightScheme
    }
    val herdrColors = (if (dark) HerdrColorsDark else HerdrColorsLight).copy(
        amoled = themeMode == ThemeMode.MIDNIGHT,
        dark = dark,
    )
    CompositionLocalProvider(LocalHerdrColors provides herdrColors) {
        MaterialExpressiveTheme(
            colorScheme = colorScheme,
            motionScheme = MotionScheme.expressive(),
            typography = HerdrTypography,
            shapes = HerdrShapes,
            content = content,
        )
    }
}

/**
 * Chrome that sits around a terminal (rails, link row, input panel, the dialogs
 * opened from there) takes its colour from the terminal itself.
 *
 * The app theme and the terminal theme are independent settings; whenever they
 * differed, the rails were one colour and the grid another, and a Light app
 * around a dark terminal put a black slab in a pale frame. Deriving the chrome
 * from the terminal's background/foreground makes the Terminal screen one
 * surface for every combination, without a new setting. The accent and status
 * families still come from Herdr, picked for the terminal's own lightness.
 */
@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
fun HerdrChromeTheme(
    background: Color,
    foreground: Color,
    content: @Composable () -> Unit,
) {
    val app = HerdrTheme
    val dark = background.luminance() < 0.4f
    val scheme = remember(background, foreground) { chromeColorScheme(background, foreground, dark) }
    val herdrColors = (if (dark) HerdrColorsDark else HerdrColorsLight).copy(
        // Pure black terminal = the AMOLED promise holds on this screen too.
        amoled = app.amoled && background == Color.Black,
        dark = dark,
    )
    CompositionLocalProvider(LocalHerdrColors provides herdrColors) {
        MaterialExpressiveTheme(
            colorScheme = scheme,
            motionScheme = MotionScheme.expressive(),
            typography = HerdrTypography,
            shapes = HerdrShapes,
            content = content,
        )
    }
}

/** [a] with [t] of [b] mixed in, opaque. */
private fun mix(a: Color, b: Color, t: Float): Color =
    b.copy(alpha = t).compositeOver(a)

internal fun chromeColorScheme(bg: Color, fg: Color, dark: Boolean): ColorScheme {
    val base = if (dark) HerdrDarkScheme else HerdrLightScheme
    val accent = base.primary
    return base.copy(
        primaryContainer = mix(bg, accent, if (dark) 0.26f else 0.20f),
        onPrimaryContainer = fg,
        secondaryContainer = mix(bg, accent, if (dark) 0.18f else 0.14f),
        onSecondaryContainer = fg,
        background = bg,
        onBackground = fg,
        surface = bg,
        onSurface = fg,
        surfaceVariant = mix(bg, fg, 0.10f),
        onSurfaceVariant = mix(fg, bg, 0.30f),
        surfaceTint = Color.Transparent,
        inverseSurface = fg,
        inverseOnSurface = bg,
        outline = mix(bg, fg, 0.38f),
        outlineVariant = mix(bg, fg, 0.14f),
        surfaceBright = mix(bg, fg, 0.12f),
        surfaceDim = bg,
        surfaceContainerLowest = bg,
        // Menus (surfaceContainer) and dialogs (surfaceContainerHigh) float
        // over live terminal text, so they sit clearly above the grid; the
        // tray (Low) stays barely there and key caps (Highest) read as caps.
        surfaceContainerLow = mix(bg, fg, 0.035f),
        surfaceContainer = mix(bg, fg, 0.10f),
        surfaceContainerHigh = mix(bg, fg, 0.13f),
        surfaceContainerHighest = mix(bg, fg, 0.15f),
    )
}
