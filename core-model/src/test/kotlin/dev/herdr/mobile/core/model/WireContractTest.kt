package dev.herdr.mobile.core.model

import kotlinx.serialization.KSerializer
import kotlinx.serialization.json.Json
import org.junit.Assert.assertEquals
import org.junit.Test

/**
 * The daemon's Rust models and these DTOs are written by hand on both sides.
 * The samples set every field and are checked by `wire_contract` in
 * `daemon/src/model.rs` too. Unlike the app, this decodes strictly: a field
 * only the daemon has fails to decode, and one only the phone has shows up
 * when the value is encoded again.
 */
class WireContractTest {
    private val strict = Json { encodeDefaults = true; explicitNulls = true }
    private val absentScroll = Regex(""","scroll":null""")

    private fun sample(name: String): String =
        checkNotNull(javaClass.getResource("/contract/$name.json")) { "missing sample $name" }.readText()

    private fun <T> roundTrip(name: String, serializer: KSerializer<T>): T {
        val value = strict.decodeFromString(serializer, sample(name))
        val again = strict.encodeToString(serializer, value).replace(absentScroll, "")
        assertEquals(strict.parseToJsonElement(sample(name)), strict.parseToJsonElement(again))
        return value
    }

    @Test
    fun `snapshot has the same fields as the daemon's`() {
        val snapshot = roundTrip("snapshot", SessionSnapshot.serializer())
        assertEquals("\"${snapshot.statusHash()}\"", sample("status-hash").trim())
    }

    @Test
    fun `event has the same fields as the daemon's`() {
        roundTrip("event", SemanticEvent.serializer())
    }
}
