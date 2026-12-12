package dev.herdr.mobile.core.network

/**
 * Follows a terminal byte stream just far enough to know whether it sits
 * between sequences (a Rex image fill must never land inside a CSI, a string
 * or a UTF-8 character), and which Kitty image ids its APCs touched (a fill
 * for an id the program re-sent or deleted since the snapshot is stale).
 */
internal class VtBoundary {
    private var state = GROUND
    private var utf8Left = 0
    private val apcHead = StringBuilder()

    /** Kitty image ids (`i=`) named by APCs since the last [reset]. */
    val touched: MutableSet<Int> = HashSet()

    val atGround: Boolean get() = state == GROUND && utf8Left == 0

    /** A snapshot replaced the terminal: it starts at ground (the daemon lifts images only there). */
    fun reset() {
        state = GROUND
        utf8Left = 0
        apcHead.setLength(0)
        touched.clear()
    }

    fun feed(bytes: ByteArray) {
        for (raw in bytes) feed(raw.toInt() and 0xff)
    }

    private fun feed(b: Int) {
        when (state) {
            GROUND -> when {
                b == ESC -> { utf8Left = 0; state = ESCAPE }
                utf8Left > 0 && b in 0x80..0xbf -> utf8Left--
                b in 0xc0..0xdf -> utf8Left = 1
                b in 0xe0..0xef -> utf8Left = 2
                b in 0xf0..0xf7 -> utf8Left = 3
                else -> utf8Left = 0
            }
            ESCAPE -> state = when (b) {
                '['.code -> CSI
                ']'.code, 'P'.code, '^'.code, 'X'.code -> STRING
                '_'.code -> { apcHead.setLength(0); APC }
                in 0x20..0x2f -> ESCAPE // intermediates
                ESC -> ESCAPE
                else -> GROUND
            }
            CSI -> if (b in 0x40..0x7e) state = GROUND else if (b == ESC) state = ESCAPE
            STRING -> when (b) {
                BEL -> state = GROUND
                ESC -> state = STRING_ESC
            }
            STRING_ESC -> state = if (b == '\\'.code) GROUND else STRING
            APC -> when (b) {
                ESC -> state = APC_ESC
                else -> if (apcHead.length < APC_HEAD) apcHead.append(b.toChar())
            }
            APC_ESC -> if (b == '\\'.code) {
                endApc()
                state = GROUND
            } else {
                state = APC
            }
        }
    }

    private fun endApc() {
        if (apcHead.isEmpty() || apcHead[0] != 'G') return
        val keys = apcHead.substring(1).substringBefore(';')
        for (pair in keys.split(',')) {
            if (pair.startsWith("i=")) pair.substring(2).toIntOrNull()?.let(touched::add)
        }
    }

    private companion object {
        const val ESC = 0x1b
        const val BEL = 0x07
        const val APC_HEAD = 256
        const val GROUND = 0
        const val ESCAPE = 1
        const val CSI = 2
        const val STRING = 3
        const val STRING_ESC = 4
        const val APC = 5
        const val APC_ESC = 6
    }
}
