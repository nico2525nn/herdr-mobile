package dev.herdr.mobile.feature.terminal

/**
 * How much history a Rex pane asks for next.
 *
 * The first snapshot carries about [initial] rows. Scrolling to the top of
 * what the engine holds asks for the next rung; the daemon guarantees at
 * least the requested rows when they exist, so a snapshot with fewer rows
 * than requested means the whole history is here and the ladder stops.
 * One request is in flight at a time. Main thread only.
 */
internal class RexHistoryLadder(initial: Int = dev.herdr.mobile.core.network.TerminalSocket.DEFAULT_REX_HISTORY_ROWS) {
    private var requested: Int? = initial
    private var held = 0
    var exhausted = false
        private set

    /** A snapshot with [historyRows] rows replaced the terminal. */
    fun received(historyRows: Int) {
        val asked = requested
        if (asked != null && historyRows < asked) exhausted = true
        held = historyRows
        requested = null
    }

    /** Rows to ask for now, or null (everything is here, or a request is pending). */
    fun next(): Int? {
        if (exhausted || requested != null) return null
        val rows = RUNGS.firstOrNull { it > held } ?: return null
        requested = rows
        return rows
    }

    companion object {
        /** The last rung is "all of it": the daemon caps at its full mirror. */
        val RUNGS = intArrayOf(1_000, 4_000, 16_000, 1_000_000)
    }
}
