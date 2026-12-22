package dev.herdr.mobile.core.network

import dev.herdr.mobile.core.model.SemanticEvent
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.channels.awaitClose
import kotlinx.coroutines.flow.buffer
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.callbackFlow
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.longOrNull
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener

/**
 * The daemon's `/v1/events` socket as a cold [Flow].
 *
 * The first signal on every (re)connect is always [Signal.Ready]; the daemon sends
 * `stream.ready` carrying its current sequence cursor and never replays history. Everything
 * after that is [Signal.Event] in strict sequence order until [Signal.Closed].
 */
class EventSocket(
    private val http: OkHttpClient,
    private val endpoint: () -> DaemonEndpoint,
) {
    sealed interface Signal {
        data class Ready(val seq: Long) : Signal
        data class Event(val event: SemanticEvent) : Signal
        data class Closed(val code: Int, val reason: String, val failed: Throwable? = null) : Signal
    }

    fun stream(): Flow<Signal> = callbackFlow {
        val ep = endpoint()
        // Token travels in the Authorization header only, never the query.
        val url = ep.wsUrl("/v1/events")
        val request = Request.Builder()
            .url(url)
            .header("X-Herdr-Backend", ep.backendMode.wire)
            .apply { ep.token?.let { header("Authorization", "Bearer $it") } }
            .build()

        val listener = object : WebSocketListener() {
            override fun onOpen(webSocket: WebSocket, response: Response) {
                // The daemon announces itself with stream.ready; nothing to do here.
            }

            override fun onMessage(webSocket: WebSocket, text: String) {
                val signal = eventSignal(text) ?: return
                if (trySend(signal).isFailure) {
                    // Dropping a semantic event would lose a short DONE.
                    // Close instead; the reconnect refetches the snapshot.
                    webSocket.close(1008, "events_lost")
                }
            }

            override fun onClosing(webSocket: WebSocket, code: Int, reason: String) {
                // Acknowledge the peer's close; onClosed/onFailure emits the
                // single Closed signal (emitting here duplicated it).
                webSocket.close(code, reason)
            }

            override fun onClosed(webSocket: WebSocket, code: Int, reason: String) {
                trySend(Signal.Closed(code, reason))
                close()
            }

            override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) {
                trySend(Signal.Closed(-1, t.message ?: response?.message.orEmpty(), t))
                close(t)
            }
        }

        val socket = http.newWebSocket(request, listener)

        awaitClose {
            try {
                socket.close(1000, "client done")
            } catch (_: Exception) {
                // Already gone; closing the flow is what matters.
            }
        }
    // A refetch can block the collector for a full REST round trip. The
    // callbackFlow producer cannot suspend, so the default 64-slot buffer
    // silently dropped events under load (then every gap forced another
    // refetch). Keep a generous bounded buffer and let backpressure surface.
    }.buffer(capacity = 1024)
}

/**
 * One `/v1/events` text frame as a signal, or null when it carries no `seq`.
 * Never throws: a shape error escaping the OkHttp callback kills the stream
 * (`jsonPrimitive` is a cast, not a safe accessor). An event this build
 * cannot decode still takes its seq, as `snapshot.required`: dropping it
 * would leave the state stale until the next event or tick.
 */
internal fun eventSignal(text: String): EventSocket.Signal? {
    val obj = try {
        HerdrJson.parseToJsonElement(text) as? kotlinx.serialization.json.JsonObject
    } catch (_: Exception) {
        null
    } ?: return null
    val type = (obj["type"] as? JsonPrimitive)?.contentOrNull ?: return null
    val seq = (obj["seq"] as? JsonPrimitive)?.longOrNull ?: return null
    if (type == SemanticEvent.TYPE_STREAM_READY) return EventSocket.Signal.Ready(seq)
    val event = try {
        HerdrJson.decodeFromJsonElement(SemanticEvent.serializer(), obj)
    } catch (_: Exception) {
        SemanticEvent(seq = seq, type = SemanticEvent.TYPE_SNAPSHOT_REQUIRED)
    }
    return EventSocket.Signal.Event(event)
}
