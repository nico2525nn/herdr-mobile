package dev.herdr.mobile.core.network

import dev.herdr.mobile.core.model.RawTerminalRecord
import dev.herdr.mobile.core.model.TerminalAttachmentState
import dev.herdr.mobile.core.model.TerminalProtocol
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive

/**
 * Pure control-record handling for [TerminalSocket]: JSON text plus the previous
 * attachment state in, the resulting state transition out. No socket, no scheduling.
 */
internal data class TerminalControlTransition(
    val state: TerminalAttachmentState,
    val inbound: TerminalInbound,
)

/**
 * Parses one text frame into the transition it causes, or null when the frame is
 * malformed or is a record this client does not know (stay attached, as before).
 */
internal fun parseTerminalControl(
    text: String,
    previous: TerminalAttachmentState.Attached?,
    fallbackPaneId: String,
    previousAttaching: TerminalAttachmentState.Attaching? = null,
): TerminalControlTransition? {
    val record = try {
        HerdrJson.decodeFromString(RawTerminalRecord.serializer(), text)
    } catch (_: Exception) {
        return null
    }
    return when (record.type) {
        TerminalProtocol.Ready.TYPE ->
            parseReadyRecord(text, previous, fallbackPaneId, previousAttaching)?.let { ready ->
                if (ready.prelude) {
                    // History metadata only. Stay Attaching until the geometry
                    // Ready arrives, or a DONE read-ack can run for a failed
                    // attach. Keep the metadata for the geometry merge.
                    TerminalControlTransition(
                        previous ?: TerminalAttachmentState.Attaching(
                            paneId = ready.paneId,
                            historyRows = ready.historyRows,
                            historyTruncated = ready.historyTruncated,
                            historyError = ready.historyError,
                            visibleOk = ready.visibleOk,
                        ),
                        ready,
                    )
                } else {
                    TerminalControlTransition(ready.toAttachedState(), ready)
                }
            }
        TerminalProtocol.Closed.TYPE -> parseClosedRecord(text)
        TerminalProtocol.Failure.TYPE -> parseFailureRecord(text)
        // Unknown control record from a newer daemon: ignore, stay attached.
        else -> null
    }
}

/** Rex terminal records (`/v1/terminal` on a Rex daemon). */
internal sealed interface RexRecord {
    /** The next binary frame is a Ghostty snapshot of [bytes] bytes. */
    data class SnapshotHeader(val bytes: Int, val historyRows: Int) : RexRecord

    /** The block's real grid, and whether this phone owns its size. */
    data class Size(val cols: Int, val rows: Int, val owner: Boolean) : RexRecord

    /** Images the last snapshot carries with zeroed pixels, to fill in. */
    data class Images(val items: List<RexImage>) : RexRecord

    /** The next binary frame is the WebP of [image]. */
    data class ImageHeader(val image: RexImage) : RexRecord
}

internal data class RexImage(val id: Int, val hash: String, val width: Int, val height: Int)

/** The daemon's `ready` says it answers `{"type":"ping"}` with a pong. */
internal fun isPingReady(text: String): Boolean {
    if (!text.contains("\"ping\"")) return false
    val obj = try {
        HerdrJson.parseToJsonElement(text).jsonObject
    } catch (_: Exception) {
        return false
    }
    return (obj["type"] as? kotlinx.serialization.json.JsonPrimitive)?.contentOrNull == "ready" &&
        (obj["ping"] as? kotlinx.serialization.json.JsonPrimitive)?.content == "true"
}

/** The daemon's `ready` says every binary frame from here on is zstd. */
internal fun isZstdReady(text: String): Boolean {
    if (!text.contains("\"compression\"")) return false
    val obj = try {
        HerdrJson.parseToJsonElement(text).jsonObject
    } catch (_: Exception) {
        return false
    }
    return (obj["type"] as? kotlinx.serialization.json.JsonPrimitive)?.contentOrNull == "ready" &&
        (obj["compression"] as? kotlinx.serialization.json.JsonPrimitive)?.contentOrNull == "zstd"
}

/** Parses a Rex-only record, or null for anything else (the Herdr records). */
internal fun parseRexRecord(text: String): RexRecord? {
    val obj = try {
        HerdrJson.parseToJsonElement(text).jsonObject
    } catch (_: Exception) {
        return null
    }
    fun primitive(key: String) = obj[key] as? kotlinx.serialization.json.JsonPrimitive
    fun int(key: String): Int? = primitive(key)?.content?.toIntOrNull()
    return when (primitive("type")?.contentOrNull) {
        "snapshot" -> {
            val bytes = int("bytes") ?: return null
            if (bytes <= 0) return null
            RexRecord.SnapshotHeader(bytes, int("historyRows") ?: 0)
        }
        "images" -> {
            val items = (obj["items"] as? kotlinx.serialization.json.JsonArray)?.mapNotNull { item ->
                (item as? kotlinx.serialization.json.JsonObject)?.let(::rexImage)
            } ?: return null
            RexRecord.Images(items)
        }
        "image" -> rexImage(obj)?.let(RexRecord::ImageHeader)
        "size" -> {
            val cols = int("cols") ?: return null
            val rows = int("rows") ?: return null
            if (cols <= 0 || rows <= 0) return null
            RexRecord.Size(cols, rows, primitive("owner")?.content == "true")
        }
        else -> null
    }
}

private fun rexImage(obj: kotlinx.serialization.json.JsonObject): RexImage? {
    fun text(key: String) = (obj[key] as? kotlinx.serialization.json.JsonPrimitive)?.contentOrNull
    val id = text("id")?.toIntOrNull() ?: return null
    // Lowercase hex only: it names a cache file and goes back in `images_want`.
    val hash = text("hash")?.takeIf { hash -> hash.length in 1..64 && hash.all { it in '0'..'9' || it in 'a'..'f' } }
        ?: return null
    val width = text("width")?.toIntOrNull()?.takeIf { it in 1..16_384 } ?: return null
    val height = text("height")?.toIntOrNull()?.takeIf { it in 1..16_384 } ?: return null
    return RexImage(id, hash, width, height)
}

/**
 * The daemon sends Ready twice: prelude Ready (history info, cols=0) then geometry
 * Ready (cols/rows, no history keys). Absent keys must NOT clobber: carry previous.
 */
internal fun parseReadyRecord(
    text: String,
    previous: TerminalAttachmentState.Attached?,
    fallbackPaneId: String,
    previousAttaching: TerminalAttachmentState.Attaching? = null,
): TerminalInbound.Ready? {
    val obj = try {
        HerdrJson.parseToJsonElement(text).jsonObject
    } catch (_: Exception) {
        return null
    }
    // `jsonPrimitive` throws when the wire value is an object/array. A
    // malformed field must degrade to its default, not kill the attach.
    fun primitive(key: String) = obj[key] as? kotlinx.serialization.json.JsonPrimitive
    fun int(key: String): Int = primitive(key)?.content?.toIntOrNull() ?: 0
    fun bool(key: String): Boolean = primitive(key)?.content == "true"
    fun optStr(key: String): String? = primitive(key)?.contentOrNull
    val hasHistory = obj.containsKey("historyRows")
    return TerminalInbound.Ready(
        paneId = primitive("paneId")?.content ?: fallbackPaneId,
        cols = int("cols"),
        rows = int("rows"),
        resumed = bool("resumed"),
        historyRows = if (hasHistory) {
            int("historyRows")
        } else {
            previous?.historyRows ?: previousAttaching?.historyRows ?: 0
        },
        historyTruncated = if (hasHistory) {
            bool("historyTruncated")
        } else {
            previous?.historyTruncated ?: previousAttaching?.historyTruncated ?: false
        },
        historyError = if (obj.containsKey("historyError")) {
            optStr("historyError")
        } else {
            previous?.historyError ?: previousAttaching?.historyError
        },
        prelude = int("cols") == 0,
        visibleOk = if (obj.containsKey("visibleOk")) {
            primitive("visibleOk")?.content != "false"
        } else {
            previous?.visibleOk ?: previousAttaching?.visibleOk ?: true
        },
    )
}

/** `{"type":"closed"}` → Detached, or null when the frame is malformed. */
internal fun parseClosedRecord(text: String): TerminalControlTransition? {
    val record = decodeControlRecord(text) ?: return null
    val reason = record.reason ?: record.message ?: "closed"
    return TerminalControlTransition(
        state = TerminalAttachmentState.Detached(reason),
        inbound = TerminalInbound.Closed(reason),
    )
}

/** `{"type":"error"}` → Failed, or null when the frame is malformed. */
internal fun parseFailureRecord(text: String): TerminalControlTransition? {
    val record = decodeControlRecord(text) ?: return null
    val code = record.code ?: "unknown"
    val message = record.message ?: "attach failed"
    return TerminalControlTransition(
        state = TerminalAttachmentState.Failed(code, message),
        inbound = TerminalInbound.Failed(code, message),
    )
}

private fun decodeControlRecord(text: String): RawTerminalRecord? =
    try {
        HerdrJson.decodeFromString(RawTerminalRecord.serializer(), text)
    } catch (_: Exception) {
        null
    }

internal fun TerminalInbound.Ready.toAttachedState(): TerminalAttachmentState.Attached =
    TerminalAttachmentState.Attached(
        paneId = paneId,
        cols = cols,
        rows = rows,
        resumed = resumed,
        historyRows = historyRows,
        historyTruncated = historyTruncated,
        historyError = historyError,
        visibleOk = visibleOk,
    )

/**
 * Burst-merge for one lane turn: live output + scroll repaints arrive as many small
 * binary frames, and forwarding each separately redraws the view N times per frame
 * (the judder under OMP output). Consecutive [TerminalInbound.Bytes] concatenate in
 * arrival order — lossless — while any control record flushes pending bytes first so
 * attach/teardown never lag; trailing bytes are flushed at the end.
 */
internal fun mergeBurst(values: List<TerminalInbound>): List<TerminalInbound> {
    val out = ArrayList<TerminalInbound>(values.size)
    val merge = ArrayDeque<ByteArray>()
    var mergedSize = 0
    fun flush() {
        if (merge.isEmpty()) return
        val bytes = ByteArray(mergedSize)
        var pos = 0
        for (chunk in merge) {
            chunk.copyInto(bytes, pos)
            pos += chunk.size
        }
        merge.clear()
        mergedSize = 0
        out += TerminalInbound.Bytes(bytes)
    }
    for (value in values) {
        if (value is TerminalInbound.Bytes) {
            merge.addLast(value.data)
            mergedSize += value.data.size
        } else {
            flush()
            out += value
        }
    }
    flush()
    return out
}
