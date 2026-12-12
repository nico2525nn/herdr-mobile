package dev.herdr.mobile.feature.settings

import dev.herdr.mobile.core.designsystem.UiMessage
import dev.herdr.mobile.core.model.DaemonUpdate

/** The connected daemon's self-update (Settings → Connection). */
interface DaemonUpdates {
    suspend fun status(): DaemonUpdate

    /** Installs the newest release; returns its tag. The daemon restarts. */
    suspend fun run(): String
}

/** Where the daemon row stands. */
sealed interface DaemonUpdateState {
    data object Unknown : DaemonUpdateState
    data object Checking : DaemonUpdateState
    data class Ready(val update: DaemonUpdate) : DaemonUpdateState
    data class Installing(val version: String?) : DaemonUpdateState
    data class Installed(val version: String) : DaemonUpdateState
    data class Failed(val message: UiMessage) : DaemonUpdateState
}
