package io.github.sagernet.libghostty

import android.content.Context
import android.content.SharedPreferences
import android.os.SystemClock

/**
 * Learns how many rows one wheel notch moves in the pane's program.
 *
 * A wheel notch has no length: the program decides how many rows it moves
 * (Codex 1, Pi 2, OpenCode 3). A program-owned pane sends one notch per row of
 * finger, as a desktop terminal does for a trackpad, and corrects from what
 * the program really did:
 * - while a gesture runs, each frame's shift over the notches sent so far is a
 *   lower bound on the stride (notches still in flight only make it smaller),
 *   so a larger stride takes effect within one round trip;
 * - when the gesture settles, shift over notches is exact and replaces the
 *   stride, up or down, so a changed program is followed after one scroll. A
 *   gesture whose last notches moved nothing hit the program's end and may
 *   only raise the stride.
 */
internal class WheelStride(
    private val context: Context,
    /** The screen's rows now, one hash each (see [CellGrid.rowSignatures]). */
    private val rowSignatures: () -> LongArray,
    /** (Re)starts the timer that calls [settle]. */
    private val restartSettleTimer: () -> Unit,
) {
    /**
     * The program (its agent name, so a pane that switches from Codex to
     * OpenCode switches stride), or null to not learn.
     */
    var key: String? = null

    private var before: LongArray? = null
    private var notches = 0
    private var lastShift = 0
    private var shiftAt = 0L
    private var notchAt = 0L

    val rowsPerNotch: Int
        get() = key?.let { learned[it] ?: prefs().getInt(it, 0).takeIf { saved -> saved > 0 } } ?: 1

    fun sent(count: Int) {
        if (key == null || count == 0) return
        if (before == null) {
            before = rowSignatures()
            notches = 0
            lastShift = 0
            shiftAt = 0L
        }
        notches += count
        notchAt = SystemClock.uptimeMillis()
        restartSettleTimer()
    }

    /** Each new frame during a gesture: raise the stride as soon as the program shows more. */
    fun frameDrawn() {
        val before = before ?: return
        val key = key ?: return
        val shift = estimateRowShift(before, rowSignatures()) ?: return
        if (shift == lastShift) return
        lastShift = shift
        shiftAt = SystemClock.uptimeMillis()
        val bound = wheelStrideLowerBound(shift, notches) ?: return
        if (bound > rowsPerNotch) record(key, bound)
    }

    fun settle() {
        val before = before ?: return
        val notches = notches
        val movedToTheEnd = shiftAt >= notchAt
        this.before = null
        this.notches = 0
        val key = key ?: return
        val shift = estimateRowShift(before, rowSignatures()) ?: return
        val sample = wheelStrideSample(shift, notches) ?: return
        val current = rowsPerNotch
        if (sample > current || (sample < current && movedToTheEnd)) record(key, sample)
    }

    private fun record(key: String, stride: Int) {
        if (learned[key] == stride) return
        learned[key] = stride
        prefs().edit().putInt(key, stride).apply()
    }

    private fun prefs(): SharedPreferences = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)

    companion object {
        const val SETTLE_MS = 300L
        private const val PREFS = "ghostty_wheel_strides"

        /** By [key]; process-wide, in front of the saved values. */
        private val learned = HashMap<String, Int>()
    }
}
