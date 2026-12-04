package dev.herdr.mobile.feature.settings

import androidx.compose.foundation.lazy.LazyListScope
import dev.herdr.mobile.core.designsystem.SettingsRow
import dev.herdr.mobile.core.designsystem.SettingsSection
import dev.herdr.mobile.core.designsystem.SettingsSwitchRow
import dev.herdr.mobile.core.designsystem.SettingsValue
import dev.herdr.mobile.core.model.AppSettings
import dev.herdr.mobile.core.model.CursorStyle
import dev.herdr.mobile.core.model.TerminalColorScheme
import dev.herdr.mobile.core.model.TerminalFont
import dev.herdr.mobile.core.model.ThemeMode

/** The sizes the Font size tile cycles through, in order. */
private fun nextFontSize(current: Int): Int = when (current) {
    in Int.MIN_VALUE..10 -> 12
    in 11..12 -> 14
    in 13..14 -> 16
    else -> 10
}

internal fun LazyListScope.settingsAppearanceSection(
    settings: AppSettings,
    viewModel: SettingsViewModel,
) {
    item(key = "appearance") {
        SettingsSection(title = "Appearance") {
            EnumRow(
                headline = "Theme",
                supporting = "App theme",
                value = settings.themeMode.displayName(),
                options = ThemeMode.entries.map { it to it.displayName() },
                onSelect = { viewModel.setThemeMode(it) },
            )
            SettingsSwitchRow(
                headline = "Dynamic color",
                supporting = "Follow the system palette",
                checked = settings.dynamicColor,
                onCheckedChange = { viewModel.setDynamicColor(it) },
            )
            EnumRow(
                headline = "Terminal theme",
                supporting = "ANSI color scheme",
                value = settings.terminalColorScheme.displayName,
                options = TerminalColorScheme.entries.map { it to it.displayName },
                onSelect = { viewModel.setTerminalScheme(it) },
            )
            EnumRow(
                headline = "Terminal font",
                supporting = "Typeface and text size (${settings.terminalFontSizeSp}sp)",
                value = settings.terminalFont.displayName,
                options = listOf(TerminalFont.MONOSPACE to TerminalFont.MONOSPACE.displayName),
                onSelect = { viewModel.setTerminalFont(it) },
            )
            SettingsRow(
                headline = "Font size",
                supporting = "${settings.terminalFontSizeSp} sp · tap to cycle 10 → 12 → 14 → 16",
                onClick = { viewModel.setFontSize(nextFontSize(settings.terminalFontSizeSp)) },
                trailing = { SettingsValue("${settings.terminalFontSizeSp}sp") },
            )
            EnumRow(
                headline = "Cursor style",
                supporting = "Terminal cursor shape",
                value = settings.cursorStyle.displayName,
                options = CursorStyle.entries.map { it to it.displayName },
                onSelect = { viewModel.setCursorStyle(it) },
            )
        }
    }
}
