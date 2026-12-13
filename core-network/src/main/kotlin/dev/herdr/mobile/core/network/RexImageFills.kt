package dev.herdr.mobile.core.network

import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.launch

/**
 * The inbound terminal stream of one connection, and the pixels of a Rex
 * snapshot's images that travel beside it (docs/rex-backend-design.md).
 *
 * A snapshot keeps its visible images in place with blank pixels and lists
 * them. Cached ones are filled here; the rest are asked for with [want] and
 * filled when they arrive. Snapshots, live bytes and fills are emitted under
 * one lock, so their order is the engine's order, and a fill:
 * - never lands inside an escape sequence or a character (it waits for the
 *   stream to reach a boundary);
 * - is dropped once the program re-sent or deleted that image id;
 * - is dropped once a newer snapshot replaced the terminal.
 *
 * With no [source] (not Rex, or images not asked for) it only forwards.
 */
@OptIn(ExperimentalCoroutinesApi::class)
internal class RexImageFills(
    private val source: RexImageSource?,
    private val scope: CoroutineScope,
    private val emit: (TerminalInbound) -> Unit,
    private val want: (List<String>) -> Unit,
    private val lane: CoroutineDispatcher = Dispatchers.Default.limitedParallelism(1),
) {
    private val lock = Any()

    /** Ids of the newest snapshot still blank, by hash (two ids may share pixels). */
    private var unfilled: Map<String, List<RexImage>> = emptyMap()
    private var epoch = 0
    private val boundary = VtBoundary()
    private val waiting = ArrayList<Pair<Int, ByteArray>>()

    fun snapshot(data: ByteArray, historyRows: Int) = synchronized(lock) {
        epoch++
        unfilled = emptyMap()
        waiting.clear()
        boundary.reset()
        emit(TerminalInbound.Snapshot(data, historyRows))
    }

    fun bytes(data: ByteArray) = synchronized(lock) {
        emit(TerminalInbound.Bytes(data))
        if (source == null) return@synchronized
        boundary.feed(data)
        if (waiting.isNotEmpty() && boundary.atGround) {
            for ((id, fill) in waiting) if (id !in boundary.touched) emit(TerminalInbound.Bytes(fill))
            waiting.clear()
        }
    }

    /** The newest snapshot's images: fills cached ones, asks for the rest. */
    fun offer(items: List<RexImage>) {
        val source = source ?: return
        val byHash = items.groupBy { it.hash }
        val offered = synchronized(lock) {
            unfilled = byHash
            epoch
        }
        scope.launch(lane) {
            val missing = byHash.keys.filter { hash ->
                val file = source.cached(hash) ?: return@filter true
                fill(source, hash, file, offered)
                false
            }
            if (missing.isNotEmpty() && offered == synchronized(lock) { epoch }) want(missing)
        }
    }

    /** An image the daemon sent on request: cache it and fill its ids. */
    fun received(image: RexImage, file: ByteArray) {
        val source = source ?: return
        scope.launch(lane) {
            source.save(image.hash, file)
            fill(source, image.hash, file, synchronized(lock) { epoch })
        }
    }

    private fun fill(source: RexImageSource, hash: String, file: ByteArray, forEpoch: Int) {
        val targets = synchronized(lock) { unfilled[hash] } ?: return
        val first = targets.first()
        val rgba = source.decode(file, first.width, first.height) ?: return
        val fills = targets.map { it.id to rexImageFill(it.id, it.width, it.height, rgba) }
        synchronized(lock) {
            if (forEpoch != epoch || unfilled[hash] == null) return
            unfilled = unfilled - hash
            for ((id, bytes) in fills) {
                when {
                    id in boundary.touched -> Unit
                    boundary.atGround -> emit(TerminalInbound.Bytes(bytes))
                    else -> waiting += id to bytes
                }
            }
        }
    }
}
