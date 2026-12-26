package io.github.sagernet.libghostty

import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.Path
import android.graphics.RectF
import android.graphics.Typeface
import kotlin.math.ceil
import kotlin.math.max

/** The engine's cursor, as of the last frame. */
internal class TerminalCursor {
    var x = -1
    var y = -1
    var previousY = -1
    var style = GridPainter.CURSOR_STYLE_BLOCK
    var visible = false
    var blinks = false

    /** 0 = the default foreground. */
    var color = 0
}

/** Draws a [CellGrid] and what sits on its cells: fonts, colours, cursor. */
internal class GridPainter(density: Float) {
    private val textPaint = Paint(Paint.ANTI_ALIAS_FLAG)
    private val boldPaint = Paint(Paint.ANTI_ALIAS_FLAG)
    private val italicPaint = Paint(Paint.ANTI_ALIAS_FLAG)
    private val boldItalicPaint = Paint(Paint.ANTI_ALIAS_FLAG)
    private val fillPaint = Paint()
    private val cursorPaint = Paint()
    private val underlineThickness = max(1f, density)
    private val underlinePath = Path()
    private val boxStroke = Paint(Paint.ANTI_ALIAS_FLAG)
    private val boxArc = RectF()

    var defaultBackground = 0xFF000000.toInt()
    var defaultForeground = 0xFFFFFFFF.toInt()

    /** The cell at the user's font size: what the view asks a PTY for. */
    var baseCell = GhosttyCellSize(1f, 1)
        private set

    /** The cell as drawn: [baseCell], or smaller for a wide remote grid. */
    var cellWidth = 1f
        private set
    var cellHeight = 1
        private set
    private var baseline = 0f

    fun setFont(typeface: Typeface, sizePx: Float, scale: Float) {
        textPaint.typeface = typeface
        boldPaint.typeface = Typeface.create(typeface, Typeface.BOLD)
        italicPaint.typeface = Typeface.create(typeface, Typeface.ITALIC)
        boldItalicPaint.typeface = Typeface.create(typeface, Typeface.BOLD_ITALIC)
        setTextSize(sizePx)
        baseCell = measureCellSize(textPaint)
        val drawn = if (scale < 1f) {
            setTextSize(sizePx * scale)
            measureCellSize(textPaint)
        } else {
            baseCell
        }
        cellWidth = drawn.widthPx
        cellHeight = drawn.heightPx
        baseline = -textPaint.fontMetrics.ascent
    }

    private fun setTextSize(sizePx: Float) {
        textPaint.textSize = sizePx
        boldPaint.textSize = sizePx
        italicPaint.textSize = sizePx
        boldItalicPaint.textSize = sizePx
    }

    /** The first [cols] cells of a row; [fillDefault] erases the row first. */
    fun drawBackground(canvas: Canvas, grid: CellGrid, rowIndex: Int, cols: Int, fillDefault: Boolean) {
        val gridBase = rowIndex * grid.cols
        val top = (rowIndex * cellHeight).toFloat()
        val bottom = top + cellHeight
        if (fillDefault) {
            fillPaint.color = defaultBackground
            canvas.drawRect(0f, top, canvas.width.toFloat(), bottom, fillPaint)
        }
        // Coalesce adjacent cells with the same background into one
        // rectangle. A colored TUI region used to cost one drawRect per
        // cell per frame; runs keep the same pixels with far fewer calls.
        var runStart = -1
        var runColor = 0
        var runEnd = -1
        fun flushBackgroundRun() {
            if (runStart < 0) return
            fillPaint.color = runColor
            canvas.drawRect(runStart * cellWidth, top, runEnd * cellWidth, bottom, fillPaint)
            runStart = -1
            runEnd = -1
        }
        for (col in 0 until cols) {
            val background = grid.background[gridBase + col]
            if (background == defaultBackground) {
                flushBackgroundRun()
                continue
            }
            val span = if (grid.flags[gridBase + col] and CellGrid.FLAG_WIDE != 0) 2 else 1
            if (runStart >= 0 && background == runColor && col == runEnd) {
                runEnd = col + span
            } else {
                flushBackgroundRun()
                runStart = col
                runEnd = col + span
                runColor = background
            }
        }
        flushBackgroundRun()
    }

    fun drawText(canvas: Canvas, grid: CellGrid, rowIndex: Int, cols: Int) {
        val gridBase = rowIndex * grid.cols
        val top = (rowIndex * cellHeight).toFloat()
        val bottom = top + cellHeight
        val rowChars = grid.rowChars[rowIndex]
        for (col in 0 until cols) {
            val flags = grid.flags[gridBase + col]
            val textLength = grid.textLength[gridBase + col]
            if (textLength == 0 || flags and CellGrid.FLAG_SPACER != 0 || flags and CellGrid.FLAG_INVISIBLE != 0) continue
            val paint = stylePaint(flags)
            paint.color = grid.foreground[gridBase + col]
            if (flags and CellGrid.FLAG_FAINT != 0) paint.alpha = FAINT_ALPHA
            val x = col * cellWidth
            val runWidth = if (flags and CellGrid.FLAG_WIDE != 0) cellWidth * 2 else cellWidth
            val textOffset = grid.textOffset[gridBase + col]
            val segments = BoxDrawingPainter.segmentsFor(rowChars[textOffset].code)
            if (segments != 0) {
                // Cell-exact strokes: the system font leaves gaps at cell edges.
                BoxDrawingPainter.drawCell(
                    canvas,
                    boxStroke,
                    fillPaint,
                    boxArc,
                    x,
                    top,
                    x + runWidth,
                    bottom,
                    segments,
                    grid.foreground[gridBase + col],
                    grid.background[gridBase + col],
                )
                continue
            }
            canvas.drawText(rowChars, textOffset, textLength, x, top + baseline, paint)
            if (flags and CellGrid.FLAG_UNDERLINE != 0) {
                drawUnderline(canvas, x, bottom, runWidth, flags ushr 16, paint)
            }
            if (flags and CellGrid.FLAG_STRIKETHROUGH != 0) {
                val middle = top + cellHeight / 2f
                canvas.drawRect(
                    x,
                    middle - underlineThickness / 2,
                    x + runWidth,
                    middle + underlineThickness / 2,
                    paint,
                )
            }
        }
    }

    private fun stylePaint(flags: Int): Paint = when {
        flags and CellGrid.FLAG_BOLD != 0 && flags and CellGrid.FLAG_ITALIC != 0 -> boldItalicPaint
        flags and CellGrid.FLAG_BOLD != 0 -> boldPaint
        flags and CellGrid.FLAG_ITALIC != 0 -> italicPaint
        else -> textPaint
    }

    private fun drawUnderline(canvas: Canvas, x: Float, bottom: Float, runWidth: Float, style: Int, paint: Paint) {
        val thickness = underlineThickness
        when (style) {
            UNDERLINE_DOUBLE -> {
                canvas.drawRect(x, bottom - 3 * thickness, x + runWidth, bottom - 2 * thickness, paint)
                canvas.drawRect(x, bottom - thickness, x + runWidth, bottom, paint)
            }
            UNDERLINE_CURLY -> {
                val amplitude = max(2f, thickness * 1.5f)
                val halfPeriod = max(2f, thickness * 2)
                underlinePath.reset()
                underlinePath.moveTo(x, bottom - thickness / 2)
                var waveX = x
                var crest = true
                while (waveX < x + runWidth) {
                    waveX = minOf(waveX + halfPeriod, x + runWidth)
                    underlinePath.lineTo(waveX, bottom - thickness / 2 - if (crest) amplitude else 0f)
                    crest = !crest
                }
                paint.style = Paint.Style.STROKE
                paint.strokeWidth = thickness
                canvas.drawPath(underlinePath, paint)
                paint.style = Paint.Style.FILL
            }
            UNDERLINE_DOTTED -> {
                val step = thickness * 3
                var dotX = x
                while (dotX < x + runWidth) {
                    canvas.drawRect(dotX, bottom - thickness, minOf(dotX + thickness, x + runWidth), bottom, paint)
                    dotX += step
                }
            }
            UNDERLINE_DASHED -> {
                val dash = runWidth / 4
                var dashX = x
                while (dashX < x + runWidth) {
                    canvas.drawRect(dashX, bottom - thickness, minOf(dashX + dash, x + runWidth), bottom, paint)
                    dashX += dash * 2
                }
            }
            else -> canvas.drawRect(x, bottom - thickness, x + runWidth, bottom, paint)
        }
    }

    fun drawCursor(canvas: Canvas, grid: CellGrid, cursor: TerminalCursor) {
        if (!cursor.visible || cursor.x < 0 || cursor.y < 0) return
        cursorPaint.color = if (cursor.color != 0) cursor.color else defaultForeground
        when (cursor.style) {
            CURSOR_STYLE_BAR -> {
                cursorPaint.style = Paint.Style.FILL
                val x = cursor.x * cellWidth
                canvas.drawRect(x, (cursor.y * cellHeight).toFloat(), x + cellWidth / 4, ((cursor.y + 1) * cellHeight).toFloat(), cursorPaint)
            }
            CURSOR_STYLE_UNDERLINE -> {
                cursorPaint.style = Paint.Style.FILL
                val x = cursor.x * cellWidth
                val bottom = ((cursor.y + 1) * cellHeight).toFloat()
                canvas.drawRect(x, bottom - cellHeight / 4f, x + cellWidth, bottom, cursorPaint)
            }
            CURSOR_STYLE_BLOCK_HOLLOW -> {
                cursorPaint.style = Paint.Style.STROKE
                cursorPaint.strokeWidth = underlineThickness
                val x = cursor.x * cellWidth
                canvas.drawRect(x, (cursor.y * cellHeight).toFloat(), x + cellWidth, ((cursor.y + 1) * cellHeight).toFloat(), cursorPaint)
            }
            else -> drawBlockCursor(canvas, grid, cursor)
        }
    }

    private fun drawBlockCursor(canvas: Canvas, grid: CellGrid, cursor: TerminalCursor) {
        cursorPaint.style = Paint.Style.FILL
        if (cursor.y >= grid.rows || cursor.x >= grid.cols || !grid.isAllocated) {
            val x = cursor.x * cellWidth
            canvas.drawRect(x, (cursor.y * cellHeight).toFloat(), x + cellWidth, ((cursor.y + 1) * cellHeight).toFloat(), cursorPaint)
            return
        }
        val gridBase = cursor.y * grid.cols
        var startCol = cursor.x
        if (grid.flags[gridBase + startCol] and CellGrid.FLAG_SPACER != 0 && startCol > 0 &&
            grid.flags[gridBase + startCol - 1] and CellGrid.FLAG_WIDE != 0
        ) {
            startCol--
        }
        val flags = grid.flags[gridBase + startCol]
        val span = if (flags and CellGrid.FLAG_WIDE != 0) 2 else 1
        val x = startCol * cellWidth
        val top = (cursor.y * cellHeight).toFloat()
        val bottom = top + cellHeight
        canvas.drawRect(x, top, x + span * cellWidth, bottom, cursorPaint)
        val textLength = grid.textLength[gridBase + startCol]
        if (textLength == 0 || flags and CellGrid.FLAG_INVISIBLE != 0) return
        val paint = stylePaint(flags)
        paint.color = grid.background[gridBase + startCol]
        canvas.drawText(
            grid.rowChars[cursor.y],
            grid.textOffset[gridBase + startCol],
            textLength,
            x,
            top + baseline,
            paint,
        )
    }

    fun drawComposingText(canvas: Canvas, composing: String, cols: Int, cursor: TerminalCursor) {
        if (cursor.x < 0 || cursor.y < 0) return
        val textWidth = textPaint.measureText(composing)
        var left = cursor.x * cellWidth
        val viewRight = cols * cellWidth
        if (left + textWidth > viewRight) left = max(0f, viewRight - textWidth)
        val top = (cursor.y * cellHeight).toFloat()
        fillPaint.color = defaultForeground
        canvas.drawRect(left, top, left + textWidth, top + cellHeight, fillPaint)
        textPaint.color = defaultBackground
        canvas.drawText(composing, left, top + baseline, textPaint)
    }

    /** A padlock beside the cursor while the program reads a password. */
    fun drawPasswordIndicator(canvas: Canvas, cols: Int, cursor: TerminalCursor) {
        if (cursor.x < 0 || cursor.y < 0) return
        val size = cellHeight * 0.5f
        var left = (cursor.x + 1) * cellWidth + size * 0.25f
        if (left + size > cols * cellWidth) left = max(0f, cursor.x * cellWidth - size * 1.25f)
        val top = cursor.y * cellHeight + (cellHeight - size) / 2f
        cursorPaint.color = if (cursor.color != 0) cursor.color else defaultForeground
        cursorPaint.style = Paint.Style.STROKE
        cursorPaint.strokeWidth = underlineThickness
        val shackleRadius = size * 0.28f
        canvas.drawArc(
            left + size / 2 - shackleRadius,
            top,
            left + size / 2 + shackleRadius,
            top + shackleRadius * 2,
            180f,
            180f,
            false,
            cursorPaint,
        )
        cursorPaint.style = Paint.Style.FILL
        canvas.drawRoundRect(
            left,
            top + shackleRadius,
            left + size,
            top + size,
            underlineThickness,
            underlineThickness,
            cursorPaint,
        )
    }

    companion object {
        fun measureCellSize(paint: Paint): GhosttyCellSize = GhosttyCellSize(
            paint.measureText("M"),
            ceil(paint.fontMetrics.descent - paint.fontMetrics.ascent).toInt(),
        )

        private const val FAINT_ALPHA = 160

        private const val CURSOR_STYLE_BAR = 0
        const val CURSOR_STYLE_BLOCK = 1
        private const val CURSOR_STYLE_UNDERLINE = 2
        private const val CURSOR_STYLE_BLOCK_HOLLOW = 3

        private const val UNDERLINE_DOUBLE = 2
        private const val UNDERLINE_CURLY = 3
        private const val UNDERLINE_DOTTED = 4
        private const val UNDERLINE_DASHED = 5
    }
}
