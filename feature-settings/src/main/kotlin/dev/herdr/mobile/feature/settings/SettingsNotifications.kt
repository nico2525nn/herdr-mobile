package dev.herdr.mobile.feature.settings

import androidx.compose.foundation.lazy.LazyListScope
import dev.herdr.mobile.core.designsystem.SettingsSection
import dev.herdr.mobile.core.designsystem.SettingsSwitchRow
import dev.herdr.mobile.core.model.AppSettings

internal fun LazyListScope.settingsNotificationsSection(
    settings: AppSettings,
    viewModel: SettingsViewModel,
) {
    item(key = "notifications") {
        SettingsSection(title = "Notifications") {
            NotificationGrantRow()
            BatteryExemptionRow()
            SettingsSwitchRow(
                headline = "Done",
                supporting = "Agent finished with new results",
                checked = settings.notifyDone,
                onCheckedChange = { viewModel.setNotifyDone(it) },
            )
            SettingsSwitchRow(
                headline = "Blocked",
                supporting = "Agent waits for input or permission",
                checked = settings.notifyBlocked,
                onCheckedChange = { viewModel.setNotifyBlocked(it) },
            )
            SettingsSwitchRow(
                headline = "Background monitoring",
                supporting = "Keep watching when the app is closed (persistent status)",
                checked = settings.backgroundMonitoring,
                onCheckedChange = { viewModel.setBackgroundMonitoring(it) },
            )
        }
    }
}
