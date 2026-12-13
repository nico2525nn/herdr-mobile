package dev.herdr.mobile.core.network

/**
 * Notices a link that stopped answering, with no traffic of its own while
 * the pane is quiet. A wait starts when the phone sends something; anything
 * arriving ends it. A wait still open after [PROBE_MS] sends one ping (a key
 * the program never echoes still gets a pong back); one still open after
 * [STALL_MS] is a stall the screen shows.
 */
internal class ResponseWatch(private val now: () -> Long) {
    private var waitingSince: Long? = null
    private var episode = 0

    /** Something went out. Returns the wait's id when this starts a new wait. */
    @Synchronized
    fun sent(): Int? {
        if (waitingSince != null) return null
        waitingSince = now()
        return ++episode
    }

    /** Something arrived. Returns true when it ended a wait. */
    @Synchronized
    fun received(): Boolean {
        if (waitingSince == null) return false
        waitingSince = null
        return true
    }

    /** When wait [id] started, while it is still open. */
    @Synchronized
    fun openSince(id: Int): Long? = waitingSince.takeIf { id == episode }

    companion object {
        const val PROBE_MS = 200L
        const val STALL_MS = 500L
    }
}
