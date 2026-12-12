package dev.herdr.mobile.core.model

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable

/**
 * A single agent-bearing pane inside a Herdr tab.
 *
 * [terminalId] is the handle the daemon passes to `herdr terminal session control`; it is
 * the only stable way to attach a live byte stream to a pane.
 */
@Serializable
data class Pane(
    val id: String,
    val tabId: String,
    val workspaceId: String,
    val label: String? = null,
    val title: String? = null,
    val agent: String? = null,
    val status: AgentStatus = AgentStatus.UNKNOWN,
    val cwd: String? = null,
    val terminalId: String? = null,
    val focused: Boolean = false,
    val revision: Long = 0,
    val tokens: Map<String, String> = emptyMap(),
    /** Host scrollback state, when the daemon can report it. */
    val scroll: PaneScroll? = null,
    /**
     * Rows advanced by one SGR wheel notch when the host read a non-default
     * agent config (OpenCode `scroll.speed`). Null uses [AgentMatrix].
     */
    val wheelRowsPerEvent: Double? = null,
) {
    /** True when the host can scroll this pane line-exactly (`pane.scroll`). */
    val hostScrollable: Boolean
        get() = (scroll?.maxOffsetFromBottom ?: 0) > 0

    /** Best available human label: explicit label, then agent, then short id. */
    val displayLabel: String
        get() = label?.takeIf { it.isNotBlank() }
            ?: agent?.takeIf { it.isNotBlank() }
            ?: title?.takeIf { it.isNotBlank() }
            ?: id
}

/** Host-side scroll position of a pane (rows above/below the viewport). */
@Serializable
data class PaneScroll(
    val offsetFromBottom: Long = 0,
    val maxOffsetFromBottom: Long = 0,
    val viewportRows: Long = 0,
)

/** A Herdr tab. Owns one or more [Pane]s. */
@Serializable
data class Tab(
    val id: String,
    val workspaceId: String,
    val label: String = "",
    val number: Int = 0,
    val status: AgentStatus = AgentStatus.UNKNOWN,
    val focused: Boolean = false,
    val panes: List<Pane> = emptyList(),
) {
    val displayLabel: String
        get() = displayLabel(home = null)

    /**
     * The label, else the active pane's directory (`~` for [home], else its
     * last component), else `#number`. Unlabelled shell tabs were all "#1".
     */
    fun displayLabel(home: String?): String =
        label.takeIf { it.isNotBlank() }
            ?: activePane?.cwd?.let { directoryName(it, home) }
            ?: "#$number"

    /**
     * Distinct harness names across panes (codex, omp, …), for the "label ·
     * harness" chip subtitle. Empty when no pane has a detected agent.
     */
    val harnessNames: List<String>
        get() = panes.mapNotNull { it.agent?.takeIf { a -> a.isNotBlank() } }.distinct()

    /** The pane that should receive keystrokes when this tab is opened. */
    val activePane: Pane?
        get() = panes.firstOrNull { it.focused } ?: panes.firstOrNull()
}

/**
 * A Herdr workspace: the unit shown as one card on Home.
 *
 * [path] is the concrete working directory and [home] the home directory the daemon used to
 * condense it, so the client can render `~/project` without guessing the user's home layout.
 */
@Serializable
data class Workspace(
    val id: String,
    val label: String,
    val path: String? = null,
    val home: String? = null,
    val number: Int = 0,
    val status: AgentStatus = AgentStatus.UNKNOWN,
    val focused: Boolean = false,
    val activeTabId: String? = null,
    val tabs: List<Tab> = emptyList(),
    val tokens: Map<String, String> = emptyMap(),
) {
    val displayPath: String?
        get() = PathDisplay.condense(path, home)
}

/** Where the Herdr client currently is, so a cold start can open the right terminal. */
@Serializable
data class Focus(
    @SerialName("workspaceId") val workspaceId: String? = null,
    @SerialName("tabId") val tabId: String? = null,
    @SerialName("paneId") val paneId: String? = null,
)

/** Herdr build metadata, surfaced in Settings so a protocol mismatch is diagnosable. */
@Serializable
data class HerdrInfo(
    val version: String? = null,
    val protocol: Int? = null,
    val binary: String? = null,
)

/** The connected daemon's release and the newest one it can install over itself. */
@Serializable
data class DaemonUpdate(
    val currentVersion: String? = null,
    val latestVersion: String? = null,
    val updateAvailable: Boolean = false,
    /** A systemd service that restarts: the only setup the in-app update works in. */
    val supervised: Boolean = false,
    val error: String? = null,
)

/** Daemon-verified Herdr update state: absent latestVersion means up to date or unknown. */
@Serializable
data class HerdrUpdate(
    val latestVersion: String? = null,
    val error: String? = null,
    /** Epoch seconds of the last completed latest.json fetch (0 = never). */
    val lastCheckedAt: Long = 0,
    /** Cached manifest notes for [latestVersion], unformatted markdown. */
    val notes: String? = null,
)

/**
 * Authoritative state for the whole session at a point in time.
 *
 * [seq] is the semantic event sequence number at the moment the snapshot was taken. A client
 * that reconnects and sees the first event with `seq > snapshot.seq + 1` has a gap and must
 * refetch; a client that receives `snapshot.seq + 1` onward can apply events directly.
 */
@Serializable
data class SessionSnapshot(
    val revision: Long,
    val seq: Long,
    val capturedAt: String? = null,
    val herdr: HerdrInfo = HerdrInfo(),
    val focus: Focus = Focus(),
    val workspaces: List<Workspace> = emptyList(),
    /** Daemon-verified Herdr update status for the Home pill; default = unknown. */
    val update: HerdrUpdate = HerdrUpdate(),
) {
    val tabCount: Int get() = workspaces.sumOf { it.tabs.size }

    val paneCount: Int get() = workspaces.sumOf { w -> w.tabs.sumOf { it.panes.size } }

    fun workspace(id: String?): Workspace? = workspaces.firstOrNull { it.id == id }

    fun tab(id: String?): Tab? {
        if (id == null) return null
        return workspaces.firstNotNullOfOrNull { w -> w.tabs.firstOrNull { it.id == id } }
    }

    fun pane(id: String?): Pane? {
        if (id == null) return null
        return workspaces.firstNotNullOfOrNull { w ->
            w.tabs.firstNotNullOfOrNull { t -> t.panes.firstOrNull { it.id == id } }
        }
    }

    /**
     * Canonical status hash over every pane. Byte-identical twin of the
     * daemon's `status_hash_of`: `paneId=status;` in snapshot order,
     * FNV-1a-64, lowercase hex. Order-sensitive on purpose: tab/workspace
     * order flips the hash so the 60s `snapshot.tick` heals order drift
     * (missed moves) as well as status drift. Both sides iterate
     * identically (workspaces by number, tabs/panes in wire order).
     */
    fun statusHash(): String {
        val canonical = workspaces
            .flatMap { it.tabs }
            .flatMap { it.panes }
            .joinToString(separator = "") {
                val scroll = it.scroll?.let { s ->
                    "${s.offsetFromBottom}:${s.maxOffsetFromBottom}:${s.viewportRows}"
                } ?: "-"
                "${it.id}=${it.status.wire}@$scroll;"
            }
        return fnv1a64Hex(canonical.toByteArray(Charsets.UTF_8))
    }
}

/** FNV-1a-64, lowercase hex16. Test vectors shared with the daemon. */
fun fnv1a64Hex(bytes: ByteArray): String {
    var hash = -0x340d631b7bdddcdbL // 0xcbf29ce484222325
    for (b in bytes) {
        hash = hash xor (b.toLong() and 0xFF)
        hash *= 0x100000001b3L
    }
    return hash.toULong().toString(16).padStart(16, '0')
}

/** `~` for [home], else the last path component (`/` for the root). */
fun directoryName(path: String, home: String?): String? {
    val trimmed = path.trimEnd('/')
    if (path.isBlank()) return null
    if (trimmed.isEmpty()) return "/"
    if (home != null && trimmed == home.trimEnd('/')) return "~"
    return trimmed.substringAfterLast('/')
}
