package dev.herdr.mobile.core.network

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import org.junit.Assert.assertEquals
import org.junit.Test

class RexImageFillsTest {
    private val cachedHash = "aa"
    private val missingHash = "bb"

    private class Source(private val cache: Map<String, ByteArray>) : RexImageSource {
        override fun cached(hash: String) = cache[hash]
        override fun save(hash: String, webp: ByteArray) {}
        override fun decode(webp: ByteArray, width: Int, height: Int) = ByteArray(width * height * 4)
    }

    private val emitted = ArrayList<String>()
    private val wanted = ArrayList<List<String>>()
    private val stream = RexImageFills(
        source = Source(mapOf(cachedHash to byteArrayOf(1))),
        scope = CoroutineScope(Dispatchers.Unconfined),
        emit = { inbound ->
            emitted += when (inbound) {
                is TerminalInbound.Snapshot -> "snapshot"
                is TerminalInbound.Bytes -> String(inbound.data).let { if (it.startsWith("\u001b_Ga=f")) "fill " + it.substringAfter("i=").substringBefore(',') else it }
                else -> inbound.toString()
            }
        },
        want = { wanted += it },
        lane = Dispatchers.Unconfined,
    )

    @Test
    fun cachedImagesFillAtOnceAndTheRestAreAskedFor() {
        stream.snapshot(byteArrayOf(0), 0)
        stream.offer(listOf(RexImage(1, cachedHash, 1, 1), RexImage(2, cachedHash, 1, 1), RexImage(3, missingHash, 1, 1)))
        assertEquals(listOf("snapshot", "fill 1", "fill 2"), emitted)
        assertEquals(listOf(listOf(missingHash)), wanted)
    }

    @Test
    fun aFillWaitsForTheStreamToLeaveASequence() {
        stream.snapshot(byteArrayOf(0), 0)
        stream.bytes("\u001b[38;5".toByteArray())
        stream.offer(listOf(RexImage(1, cachedHash, 1, 1)))
        stream.bytes(";2mx".toByteArray())
        assertEquals(listOf("snapshot", "\u001b[38;5", ";2mx", "fill 1"), emitted)
    }

    @Test
    fun aFillIsDroppedForAnIdTheProgramReplacedOrAnOlderSnapshot() {
        stream.snapshot(byteArrayOf(0), 0)
        stream.offer(listOf(RexImage(3, missingHash, 1, 1), RexImage(4, missingHash, 1, 1)))
        stream.bytes("\u001b_Ga=d,d=I,i=3\u001b\\".toByteArray())
        stream.received(RexImage(3, missingHash, 1, 1), byteArrayOf(1))
        assertEquals("id 3 was deleted since the snapshot", "fill 4", emitted.last())

        stream.offer(listOf(RexImage(5, missingHash, 1, 1)))
        stream.snapshot(byteArrayOf(0), 0)
        stream.received(RexImage(5, missingHash, 1, 1), byteArrayOf(1))
        assertEquals("snapshot", emitted.last())
    }
}
