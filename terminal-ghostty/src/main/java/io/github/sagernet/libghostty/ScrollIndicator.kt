package io.github.sagernet.libghostty

import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.Path
import android.os.SystemClock
import kotlin.math.hypot
import kotlin.math.max

/** Where the viewport is in the local history, and how that is shown. */
internal class ScrollIndicator(private val density: Float) {
    /** Rows: the whole history, the viewport's top, and its height. */
    var total = 0L
        private set
    var offset = 0L
        private set
    var length = 0L
        private set

    private var activityAt = 0L
    private var chipX = 0f
    private var chipY = 0f
    private val barPaint = Paint(Paint.ANTI_ALIAS_FLAG)
    private val chipPaint = Paint(Paint.ANTI_ALIAS_FLAG)
    private val chipArrow = Path()

    val atBottom: Boolean
        get() = offset + length >= total

    /** Takes the engine's `[total, offset, length]`. */
    fun update(scrollbar: LongArray) {
        total = scrollbar[0]
        offset = scrollbar[1]
        length = scrollbar[2]
    }

    fun noteActivity() {
        activityAt = SystemClock.uptimeMillis()
    }

    fun onViewSize(width: Int, height: Int) {
        chipX = width - JUMP_CHIP_CENTER_OFFSET_DP * density
        chipY = height - JUMP_CHIP_CENTER_OFFSET_DP * density
    }

    fun hitsJumpChip(x: Float, y: Float): Boolean =
        !atBottom && hypot(x - chipX, y - chipY) <= JUMP_CHIP_RADIUS_DP * JUMP_CHIP_TAP_SLOP_SCALE * density

    /** The scrollbar, for a moment after the last scroll. Returns true while it fades. */
    fun drawBar(canvas: Canvas, width: Int, height: Int): Boolean {
        if (total <= length) return false
        val elapsed = SystemClock.uptimeMillis() - activityAt
        if (elapsed > SCROLLBAR_FADE_END_MS) return false
        val alpha = if (elapsed <= SCROLLBAR_FADE_START_MS) {
            255
        } else {
            (255 * (SCROLLBAR_FADE_END_MS - elapsed) / (SCROLLBAR_FADE_END_MS - SCROLLBAR_FADE_START_MS)).toInt()
        }
        val barWidth = 3 * density
        val right = width - 2 * density
        val trackHeight = height.toFloat()
        val top = trackHeight * offset / total
        val thumbHeight = max(16 * density, trackHeight * length / total)
        barPaint.color = SCROLLBAR_COLOR
        barPaint.alpha = alpha
        canvas.drawRoundRect(
            right - barWidth,
            top,
            right,
            (top + thumbHeight).coerceAtMost(trackHeight),
            barWidth / 2,
            barWidth / 2,
            barPaint,
        )
        return elapsed > SCROLLBAR_FADE_START_MS
    }

    /** The "jump to bottom" chip, while the viewport is above the live bottom. */
    fun drawJumpChip(canvas: Canvas) {
        if (atBottom) return
        val radius = JUMP_CHIP_RADIUS_DP * density
        chipPaint.style = Paint.Style.FILL
        chipPaint.color = JUMP_CHIP_BACKGROUND
        canvas.drawCircle(chipX, chipY, radius, chipPaint)
        val span = radius * JUMP_CHIP_ARROW_SPAN_SCALE
        chipArrow.reset()
        chipArrow.moveTo(chipX - span, chipY - span * 0.5f)
        chipArrow.lineTo(chipX, chipY + span * 0.5f)
        chipArrow.lineTo(chipX + span, chipY - span * 0.5f)
        chipPaint.style = Paint.Style.STROKE
        chipPaint.strokeWidth = JUMP_CHIP_STROKE_DP * density
        chipPaint.color = JUMP_CHIP_ARROW_COLOR
        canvas.drawPath(chipArrow, chipPaint)
    }

    private companion object {
        const val SCROLLBAR_FADE_START_MS = 800L
        const val SCROLLBAR_FADE_END_MS = 1400L
        const val SCROLLBAR_COLOR = 0xB3AAAAAA.toInt()
        const val JUMP_CHIP_RADIUS_DP = 18f
        const val JUMP_CHIP_CENTER_OFFSET_DP = 32f
        const val JUMP_CHIP_TAP_SLOP_SCALE = 1.5f
        const val JUMP_CHIP_ARROW_SPAN_SCALE = 0.45f
        const val JUMP_CHIP_STROKE_DP = 2f
        const val JUMP_CHIP_BACKGROUND = 0xCC2A2A2E.toInt()
        const val JUMP_CHIP_ARROW_COLOR = 0xFFE0E0E0.toInt()
    }
}
