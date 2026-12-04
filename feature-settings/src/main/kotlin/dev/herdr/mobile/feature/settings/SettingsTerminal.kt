package dev.herdr.mobile.feature.settings

import androidx.compose.foundation.lazy.LazyListScope
import dev.herdr.mobile.core.designsystem.SettingsSection
import dev.herdr.mobile.core.designsystem.SettingsSwitchRow
import dev.herdr.mobile.core.model.AppSettings
import dev.herdr.mobile.core.model.ScrollMode
import dev.herdr.mobile.core.model.SwipeBehavior

internal fun LazyListScope.settingsTerminalSection(
    settings: AppSettings,
    viewModel: SettingsViewModel,
) {
    item(key = "terminal") {
        SettingsSection(title = "Terminal") {
            SettingsSwitchRow(
                headline = "Extra keys",
                supporting = "Two-row key bar above the panel",
                checked = settings.extraKeysEnabled,
                onCheckedChange = { viewModel.setExtraKeysEnabled(it) },
            )
            SettingsSwitchRow(
                headline = "CJK pre-input",
                supporting = "Compose in a text field, send on commit",
                checked = settings.cjkInputEnabled,
                onCheckedChange = { viewModel.setCjkInputEnabled(it) },
            )
            EnumRow(
                headline = "Scroll mode",
                supporting = "How a swipe scrolls full-screen apps",
                value = settings.scrollMode.displayName,
                options = ScrollMode.entries.map { it to it.displayName },
                onSelect = { viewModel.setScrollMode(it) },
            )
            EnumRow(
                headline = "Panel swipe",
                supporting = "Horizontal swipe inside the panel",
                value = settings.swipeBehavior.displayName,
                options = SwipeBehavior.entries.map { it to it.displayName },
                onSelect = { viewModel.setSwipeBehavior(it) },
            )
            SettingsSwitchRow(
                headline = "Haptic feedback",
                supporting = "Vibrate on extra-key taps",
                checked = settings.hapticFeedback,
                onCheckedChange = { viewModel.setHaptic(it) },
            )
            SettingsSwitchRow(
                headline = "Bell vibration",
                supporting = "Vibrate on terminal bell",
                checked = settings.bellVibration,
                onCheckedChange = { viewModel.setBellVibration(it) },
            )
            SettingsSwitchRow(
                headline = "Terminal diagnostics",
                supporting = "Overlay scroll state (debug, no content)",
                checked = settings.showScrollDiagnostics,
                onCheckedChange = { viewModel.setShowScrollDiagnostics(it) },
            )
        }
    }
}
