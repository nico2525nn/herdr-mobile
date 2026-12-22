package dev.herdr.mobile.feature.settings

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.PowerManager
import android.provider.Settings
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalContext
import androidx.core.app.NotificationManagerCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import dev.herdr.mobile.core.designsystem.SettingsRow
import dev.herdr.mobile.core.designsystem.SettingsValue

/**
 * A system grant, read now and re-read on every resume (the user may have just
 * flipped it in system settings and come back).
 */
@Composable
private fun rememberSystemGrant(read: (Context) -> Boolean): Boolean {
    val context = LocalContext.current
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    var granted by remember { mutableStateOf(read(context)) }
    DisposableEffect(lifecycle, context) {
        val observer = LifecycleEventObserver { _, event ->
            if (event == Lifecycle.Event.ON_RESUME) granted = read(context)
        }
        lifecycle.addObserver(observer)
        onDispose { lifecycle.removeObserver(observer) }
    }
    return granted
}

/**
 * System grant state (M7): the Done/Blocked toggles are meaningless when the OS
 * denies notifications — say so, with the tile opening system settings, instead
 * of silently dropping every alert.
 */
@Composable
internal fun NotificationGrantRow() {
    val context = LocalContext.current
    val granted = rememberSystemGrant {
        NotificationManagerCompat.from(it).areNotificationsEnabled()
    }
    if (granted) return
    SettingsRow(
        headline = "System notifications off",
        supporting = "Alerts are blocked by Android — tap to open system settings",
        onClick = {
            context.startActivity(
                Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS)
                    .putExtra(Settings.EXTRA_APP_PACKAGE, context.packageName),
            )
        },
        trailing = { SettingsValue("Open") },
    )
}

/**
 * Doze guidance (B2): Android suspends SSE/SSH network in Doze unless the user
 * exempts the app — there is no FCM fallback (self-hosted daemon), so without
 * this overnight alerts silently stop. The tile opens the one-tap system dialog.
 */
@Composable
internal fun BatteryExemptionRow() {
    val context = LocalContext.current
    val exempt = rememberSystemGrant {
        (it.getSystemService(Context.POWER_SERVICE) as PowerManager)
            .isIgnoringBatteryOptimizations(it.packageName)
    }
    if (exempt) return
    SettingsRow(
        headline = "Battery optimization on",
        supporting = "Doze pauses monitoring overnight — tap to exempt",
        onClick = {
            runCatching {
                context.startActivity(
                    Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS)
                        .setData(Uri.parse("package:${context.packageName}")),
                )
            }.onFailure { android.util.Log.w("HerdrSettings", "battery optimization screen unavailable", it) }
        },
        trailing = { SettingsValue("Exempt") },
    )
}
