package io.github.sagernet.libghostty

/**
 * Turn finger travel into whole wheel notches without losing the sub-notch
 * remainder. A fling that exceeds [cap] deliberately drops the excess (the cap
 * is the flood guard), but ordinary deltas carry their fraction into the next
 * event, which matters for fractional agent strides.
 *
 * @return emitted notches (signed) and the accumulator left for next time.
 */
internal fun takeWheelNotches(
    accumulator: Float,
    rowsPerNotch: Float,
    cap: Int,
): Pair<Int, Float> {
    if (accumulator == 0f || !accumulator.isFinite()) return 0 to accumulator
    val stride = rowsPerNotch.coerceAtLeast(0.01f)
    val requested = (accumulator / stride).toInt()
    if (requested == 0) return 0 to accumulator
    val bound = cap.coerceAtLeast(1)
    val emitted = requested.coerceIn(-bound, bound)
    val remainder = if (emitted == requested) accumulator - requested * stride else 0f
    return emitted to remainder
}

/** Integer variant for the xterm mouse-tracking path (one notch = 3 rows). */
internal fun takeMouseWheelNotches(
    accumulator: Int,
    rowsPerNotch: Int,
    cap: Int,
    carryExcess: Boolean = false,
): Pair<Int, Int> {
    val stride = rowsPerNotch.coerceAtLeast(1)
    val requested = accumulator / stride
    if (requested == 0) return 0 to accumulator
    val bound = cap.coerceAtLeast(1)
    val emitted = requested.coerceIn(-bound, bound)
    val remainder = if (emitted == requested || carryExcess) accumulator - emitted * stride else 0
    return emitted to remainder
}

/**
 * How many rows the content moved between two grids, from per-row
 * signatures (0 = blank row, never matched). Positive: the content moved up
 * (`after[i] == before[i + shift]`), as a wheel-down scroll does. Null when
 * no shift explains enough of the non-blank rows (the screen was redrawn,
 * not scrolled).
 */
internal fun estimateRowShift(before: LongArray, after: LongArray): Int? {
    val n = minOf(before.size, after.size)
    if (n < 4) return null
    var bestShift = 0
    var bestScore = -1
    var bestOverlap = 0
    for (shift in -(n - 1)..(n - 1)) {
        var score = 0
        var overlap = 0
        for (i in 0 until n) {
            val j = i + shift
            if (j < 0 || j >= n) continue
            val a = after[i]
            val b = before[j]
            if (a == 0L || b == 0L) continue
            overlap++
            if (a == b) score++
        }
        if (score > bestScore || (score == bestScore && kotlin.math.abs(shift) < kotlin.math.abs(bestShift))) {
            bestShift = shift
            bestScore = score
            bestOverlap = overlap
        }
    }
    if (bestScore < 3 || bestScore * 10 < bestOverlap * 6) return null
    return bestShift
}

/**
 * Rows one wheel notch moved the program, from a settled gesture: the shift
 * over the notches sent, or null when the sample says nothing (no movement
 * or a direction mismatch). A slow drag settles after every notch, so a
 * single notch is a sample too: its shift is exact.
 */
internal fun wheelStrideSample(shiftRows: Int, notches: Int): Int? {
    if (notches == 0 || shiftRows == 0) return null
    if ((shiftRows > 0) != (notches > 0)) return null
    val stride = (kotlin.math.abs(shiftRows).toFloat() / kotlin.math.abs(notches)).let { kotlin.math.round(it).toInt() }
    return stride.takeIf { it in 1..10 }
}

/**
 * The least rows one notch can move the program, from a frame mid-gesture:
 * the shift over every notch sent so far. Notches still in flight only make
 * the true stride larger, so this never overshoots it.
 */
internal fun wheelStrideLowerBound(shiftRows: Int, notchesSent: Int): Int? {
    if (notchesSent == 0 || shiftRows == 0) return null
    if ((shiftRows > 0) != (notchesSent > 0)) return null
    val shift = kotlin.math.abs(shiftRows)
    val sent = kotlin.math.abs(notchesSent)
    return ((shift + sent - 1) / sent).takeIf { it in 1..10 }
}
