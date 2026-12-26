package io.github.sagernet.libghostty

import java.nio.ByteBuffer

/**
 * The cells of the last frame, as resolved from the engine's snapshot records:
 * what the painter draws, and what selection, link detection and the wheel
 * stride read back.
 */
internal class CellGrid {
    /** The grid's size. The buffers follow on [allocate]. */
    var cols = 80
    var rows = 24

    var foreground = IntArray(0)
        private set
    var background = IntArray(0)
        private set
    var textOffset = IntArray(0)
        private set
    var textLength = IntArray(0)
        private set

    /** The engine's cell flags ([FLAG_BOLD] …), underline style above bit 16. */
    var flags = IntArray(0)
        private set
    var rowChars = emptyArray<CharArray>()
        private set

    private var selectionStart = IntArray(0)
    private var selectionEnd = IntArray(0)
    private var selectionEndWide = BooleanArray(0)

    /** The rows read since [resetDirty]; -1 for none. */
    var dirtyMinRow = -1
        private set
    var dirtyMaxRow = -1
        private set

    /** False between a size change and [allocate]. */
    val isAllocated: Boolean
        get() = foreground.size == rows * cols

    fun allocate() {
        if (!isAllocated) {
            foreground = IntArray(rows * cols)
            background = IntArray(rows * cols)
            textOffset = IntArray(rows * cols)
            textLength = IntArray(rows * cols)
            flags = IntArray(rows * cols)
        }
        if (rowChars.size != rows) {
            rowChars = Array(rows) { CharArray(0) }
        }
        if (selectionStart.size != rows) {
            selectionStart = IntArray(rows) { -1 }
            selectionEnd = IntArray(rows) { -1 }
            selectionEndWide = BooleanArray(rows)
        }
    }

    fun resetDirty() {
        dirtyMinRow = -1
        dirtyMaxRow = -1
    }

    /** Forgets the selected ranges until the next frame reports them. */
    fun forgetSelection() {
        selectionStart.fill(-1)
        selectionEnd.fill(-1)
    }

    /**
     * Reads one row record at [buffer]'s position and leaves it at the next
     * one. Returns the row, or -1 for a row outside the grid.
     */
    fun readRow(
        buffer: ByteBuffer,
        snapshotCols: Int,
        defaultForeground: Int,
        defaultBackground: Int,
        selectionForeground: Int?,
        selectionBackground: Int?,
    ): Int {
        val rowIndex = buffer.int
        val selectedFrom = buffer.int
        val selectedTo = buffer.int
        val textUnits = buffer.int
        val rowInGrid = rowIndex < rows
        if (rowInGrid) {
            if (dirtyMinRow < 0 || rowIndex < dirtyMinRow) dirtyMinRow = rowIndex
            if (rowIndex > dirtyMaxRow) dirtyMaxRow = rowIndex
            selectionStart[rowIndex] = selectedFrom
            selectionEnd[rowIndex] = selectedTo
            selectionEndWide[rowIndex] = false
        }
        val cellsPosition = buffer.position()
        val textPosition = cellsPosition + snapshotCols * CELL_RECORD_BYTES

        buffer.position(textPosition)
        if (rowInGrid && rowChars[rowIndex].size < textUnits) {
            rowChars[rowIndex] = CharArray(textUnits)
        }
        if (rowInGrid) {
            val chars = rowChars[rowIndex]
            for (i in 0 until textUnits) chars[i] = buffer.char
        }
        val nextRecord = textPosition + textUnits * 2 + if (textUnits % 2 != 0) 2 else 0

        buffer.position(cellsPosition)
        val colCount = if (rowInGrid) minOf(snapshotCols, cols) else 0
        val gridBase = rowIndex * cols
        for (col in 0 until snapshotCols) {
            val cellForeground = buffer.int
            val cellBackground = buffer.int
            val cellTextOffset = buffer.short.toInt() and 0xFFFF
            val cellTextLength = buffer.short.toInt() and 0xFFFF
            val cellFlags = buffer.short.toInt() and 0xFFFF
            val underlineStyle = buffer.short.toInt() and 0x7
            if (col >= colCount) continue
            if (col == selectedTo && cellFlags and FLAG_WIDE != 0) {
                selectionEndWide[rowIndex] = true
            }
            var effectiveForeground = if (cellFlags and FLAG_FG_DEFAULT != 0) defaultForeground else cellForeground
            var effectiveBackground = if (cellFlags and FLAG_BG_NONE != 0) defaultBackground else cellBackground
            if (cellFlags and FLAG_INVERSE != 0) {
                val swap = effectiveForeground
                effectiveForeground = effectiveBackground
                effectiveBackground = swap
            }
            if (selectedFrom >= 0 && col >= selectedFrom && col <= selectedTo) {
                if (selectionBackground != null) {
                    effectiveBackground = selectionBackground
                    if (selectionForeground != null) effectiveForeground = selectionForeground
                } else {
                    val swap = effectiveForeground
                    effectiveForeground = effectiveBackground
                    effectiveBackground = swap
                }
            }
            foreground[gridBase + col] = effectiveForeground
            background[gridBase + col] = effectiveBackground
            textOffset[gridBase + col] = cellTextOffset
            textLength[gridBase + col] = cellTextLength
            flags[gridBase + col] = cellFlags or (underlineStyle shl 16)
        }
        buffer.position(nextRecord)
        return if (rowInGrid) rowIndex else -1
    }

    class SelectionBounds(
        val top: Int,
        val topCol: Int,
        val bottom: Int,
        val bottomCol: Int,
    )

    fun selectionBounds(): SelectionBounds? {
        var top = -1
        var bottom = -1
        for (row in selectionStart.indices) {
            if (selectionStart[row] >= 0) {
                if (top < 0) top = row
                bottom = row
            }
        }
        if (top < 0) return null
        return SelectionBounds(top, selectionStart[top], bottom, selectionEnd[bottom])
    }

    fun selectionEndExtraCols(row: Int): Int = if (row < selectionEndWide.size && selectionEndWide[row]) 1 else 0

    /** One FNV-1a hash per grid row over its cell text; 0 for a blank row. */
    fun rowSignatures(): LongArray {
        val out = LongArray(rows)
        if (textLength.size != rows * cols) return out
        for (row in 0 until minOf(rows, rowChars.size)) {
            val chars = rowChars[row]
            var hash = -0x340d631b7bdddcdbL
            var blank = true
            val base = row * cols
            for (col in 0 until cols) {
                val length = textLength[base + col]
                val offset = textOffset[base + col]
                if (length == 0 || offset + length > chars.size) continue
                for (k in offset until offset + length) {
                    val ch = chars[k]
                    if (ch != ' ') blank = false
                    hash = (hash xor ch.code.toLong()) * 0x100000001b3L
                }
                hash = (hash xor col.toLong()) * 0x100000001b3L
            }
            out[row] = if (blank) 0L else hash or 1L
        }
        return out
    }

    /** The URL matching [pattern] that covers a cell, if any. */
    fun urlAt(row: Int, col: Int, pattern: Regex): String? {
        if (row >= rows || !isAllocated || row >= rowChars.size) return null
        val chars = rowChars[row]
        val builder = StringBuilder(cols)
        val columnStart = IntArray(cols)
        val gridBase = row * cols
        for (c in 0 until cols) {
            columnStart[c] = builder.length
            if (flags[gridBase + c] and FLAG_SPACER != 0) continue
            val length = textLength[gridBase + c]
            val offset = textOffset[gridBase + c]
            if (length == 0 || offset + length > chars.size) {
                builder.append(' ')
            } else {
                builder.append(chars, offset, length)
            }
        }
        val pressIndex = columnStart[col.coerceIn(0, cols - 1)]
        for (match in pattern.findAll(builder)) {
            if (pressIndex >= match.range.first && pressIndex <= match.range.last) {
                return match.value.trimEnd('.', ',', ';', ':', ')', ']', '>', '"', '\'')
            }
        }
        return null
    }

    companion object {
        const val ROW_HEADER_BYTES = 16
        const val CELL_RECORD_BYTES = 16

        const val FLAG_BOLD = 1 shl 0
        const val FLAG_ITALIC = 1 shl 1
        const val FLAG_FAINT = 1 shl 2
        const val FLAG_UNDERLINE = 1 shl 3
        const val FLAG_STRIKETHROUGH = 1 shl 4
        const val FLAG_INVERSE = 1 shl 5
        const val FLAG_INVISIBLE = 1 shl 6
        const val FLAG_WIDE = 1 shl 7
        const val FLAG_SPACER = 1 shl 8
        const val FLAG_FG_DEFAULT = 1 shl 9
        const val FLAG_BG_NONE = 1 shl 10
    }
}
