package dev.herdr.mobile.core.network

import dev.herdr.mobile.core.model.AgentReport
import dev.herdr.mobile.core.model.HealthReport
import dev.herdr.mobile.core.model.DaemonUpdate
import dev.herdr.mobile.core.model.HerdrUpdate
import dev.herdr.mobile.core.model.InputRequest
import dev.herdr.mobile.core.model.Pane
import dev.herdr.mobile.core.model.ResizeRequest
import dev.herdr.mobile.core.model.SessionSnapshot
import dev.herdr.mobile.core.model.Workspace
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.serialization.builtins.ListSerializer
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.long
import kotlinx.serialization.json.put
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import java.io.IOException
import java.net.URLEncoder
import java.util.concurrent.TimeUnit

private val JSON_MEDIA = "application/json; charset=utf-8".toMediaType()

/** Thrown when the daemon answered with an error status or an error body. */
class DaemonException(val code: String, override val message: String, val httpStatus: Int = 0) :
    IOException("$code: $message")

/**
 * Thin suspend wrapper over the daemon REST surface. No caching, no retry, no state: every
 * call is one HTTP round trip so [HerdrClient] owns the only synchronization policy.
 */
class DaemonApi(
    private val http: OkHttpClient,
    private val endpoint: DaemonEndpoint,
) {
    private fun request(method: String, path: String, body: String? = null): Request {
        val url = endpoint.httpBase.resolve(path.trimStart('/'))
            ?: throw DaemonException("bad_url", "Cannot resolve $path against ${endpoint.httpBase}")
        val builder = Request.Builder().url(url)
            .header("X-Herdr-Backend", endpoint.backendMode.wire)
        endpoint.token?.let { builder.header("Authorization", "Bearer $it") }
        when (method) {
            "GET" -> builder.get()
            "POST" -> builder.post((body ?: "").toRequestBody(JSON_MEDIA))
            else -> error("unsupported method $method")
        }
        return builder.build()
    }

    private suspend fun execute(request: Request): String = withContext(Dispatchers.IO) {
        http.newCall(request).execute().use { response ->
            val text = response.body?.string().orEmpty()
            if (!response.isSuccessful) {
                throw mapError(response.code, text)
            }
            text
        }
    }

    private fun mapError(status: Int, text: String): DaemonException {
        if (status == 401) return DaemonException("unauthorized", "Daemon rejected the bearer token", 401)
        return try {
            val obj = HerdrJson.parseToJsonElement(text).jsonObject
            val err = obj["error"]?.jsonObject
            // Preserve unknown typed server codes (including core `unavailable`)
            // and message; view models surface them instead of treating them as success.
            val code = err?.get("code")?.jsonPrimitive?.contentOrNull ?: "http_$status"
            val message = err?.get("message")?.jsonPrimitive?.contentOrNull ?: text.ifBlank { "HTTP $status" }
            DaemonException(code, message, status)
        } catch (_: Exception) {
            DaemonException("http_$status", text.ifBlank { "HTTP $status" }, status)
        }
    }

    private suspend fun post(path: String, body: String): JsonObject {
        val text = execute(request("POST", path, body))
        return HerdrJson.parseToJsonElement(text).jsonObject
    }

    private inline fun <reified T> decode(text: String): T = HerdrJson.decodeFromString(text)

    suspend fun health(): HealthReport = decode(execute(request("GET", "v1/health")))

    suspend fun snapshot(): SessionSnapshot = decode(execute(request("GET", "v1/snapshot")))

    suspend fun workspaces(): WorkspacesResponse {
        val text = execute(request("GET", "v1/workspaces"))
        val obj = HerdrJson.parseToJsonElement(text).jsonObject
        return WorkspacesResponse(
            revision = obj["revision"]?.jsonPrimitive?.long ?: 0,
            seq = obj["seq"]?.jsonPrimitive?.long ?: 0,
            workspaces = HerdrJson.decodeFromJsonElement(
                ListSerializer(Workspace.serializer()),
                obj["workspaces"] ?: JsonArray(emptyList()),
            ),
        )
    }

    suspend fun panes(): PanesResponse {
        val text = execute(request("GET", "v1/panes"))
        val obj = HerdrJson.parseToJsonElement(text).jsonObject
        return PanesResponse(
            revision = obj["revision"]?.jsonPrimitive?.long ?: 0,
            seq = obj["seq"]?.jsonPrimitive?.long ?: 0,
            panes = HerdrJson.decodeFromJsonElement(
                ListSerializer(Pane.serializer()),
                obj["panes"] ?: JsonArray(emptyList()),
            ),
        )
    }

    suspend fun sendInput(paneId: String, text: String, base64: Boolean = false) {
        val body = HerdrJson.encodeToString(
            InputRequest.serializer(),
            InputRequest(encoding = if (base64) "base64" else "utf-8", text = text),
        )
        post("v1/pane/${paneId.url()}/input", body)
    }

    suspend fun interrupt(paneId: String) {
        post("v1/pane/${paneId.url()}/interrupt", "{}")
    }

    suspend fun resizePane(paneId: String, cols: Int, rows: Int) {
        val body = HerdrJson.encodeToString(ResizeRequest.serializer(), ResizeRequest(cols, rows))
        post("v1/pane/${paneId.url()}/resize", body)
    }

    suspend fun reportAgent(report: AgentReport) {
        post("v1/agent/report", HerdrJson.encodeToString(AgentReport.serializer(), report))
    }

    suspend fun createTab(workspaceId: String, label: String?, focus: Boolean = true): String {
        val body = buildJsonObject {
            put("workspaceId", workspaceId)
            if (label != null) put("label", label)
            put("focus", focus)
        }.toString()
        val obj = post("v1/tab", body)
        return obj["tabId"]?.jsonPrimitive?.contentOrNull
            ?: throw DaemonException("bad_response", "tab.create returned no tabId")
    }

    suspend fun closeTab(tabId: String) {
        post("v1/tab/${tabId.url()}/close", "{}")
    }

    /** Focus = read-ack: Herdr clears a done agent to idle on focus. */
    suspend fun focusTab(tabId: String) {
        post("v1/tab/${tabId.url()}/focus", "{}")
    }

    /** Focus exactly the pane; `tab.focus` activates the tab's last pane, not a split sibling. */
    suspend fun focusPane(paneId: String) {
        post("v1/pane/${paneId.url()}/focus", "{}")
    }

    suspend fun renameTab(tabId: String, label: String) {
        val body = buildJsonObject { put("label", label) }.toString()
        post("v1/tab/${tabId.url()}/rename", body)
    }

    suspend fun createWorkspace(label: String?, cwd: String?, focus: Boolean = true): String {
        val body = buildJsonObject {
            if (label != null) put("label", label)
            if (cwd != null) put("cwd", cwd)
            put("focus", focus)
        }.toString()
        val obj = post("v1/workspace", body)
        return obj["workspaceId"]?.jsonPrimitive?.contentOrNull
            ?: throw DaemonException("bad_response", "workspace.create returned no workspaceId")
    }

    suspend fun renameWorkspace(workspaceId: String, label: String) {
        val body = buildJsonObject { put("label", label) }.toString()
        post("v1/workspace/${workspaceId.url()}/rename", body)
    }

    suspend fun closeWorkspace(workspaceId: String) {
        post("v1/workspace/${workspaceId.url()}/close", "{}")
    }

    suspend fun moveTab(tabId: String, insertIndex: Long) {
        val body = buildJsonObject { put("insertIndex", insertIndex) }.toString()
        post("v1/tab/${tabId.url()}/move", body)
    }

    suspend fun moveWorkspace(workspaceId: String, insertIndex: Long) {
        val body = buildJsonObject { put("insertIndex", insertIndex) }.toString()
        post("v1/workspace/${workspaceId.url()}/move", body)
    }

    /** Update availability: latest verified Herdr release for the Home pill. */
    suspend fun herdrUpdateStatus(): HerdrUpdate {
        val text = execute(request("GET", "v1/herdr/update"))
        val obj = HerdrJson.parseToJsonElement(text).jsonObject
        // latestVersion is the only field the pill needs; the rest rides the
        // snapshot block. Absent = up to date or checker failed silently.
        return HerdrUpdate(
            latestVersion = obj["latestVersion"]?.jsonPrimitive?.contentOrNull?.ifBlank { null },
            error = obj["error"]?.jsonPrimitive?.contentOrNull?.ifBlank { null },
            lastCheckedAt = obj["lastCheckedAt"]?.jsonPrimitive?.long ?: 0,
        )
    }

    /**
     * Run `herdr update --handoff` on the daemon host. Long call (download +
     * install + handoff beat); callers show progress from the returned log.
     */
    suspend fun runHerdrUpdate(): String {
        // Download + install + handoff + manifest fetch routinely exceeds the
        // REST client's 15 s read timeout; a timeout here reported failure
        // while the daemon kept updating (retry then hit "already running").
        // No per-read deadline: the handler is silent until it finishes. The
        // call timeout is the real bound (the daemon's worst case is longer).
        val updateHttp = http.newBuilder()
            .readTimeout(0, TimeUnit.MILLISECONDS)
            .callTimeout(300, TimeUnit.SECONDS)
            .build()
        val text = withContext(Dispatchers.IO) {
            updateHttp.newCall(request("POST", "v1/herdr/update/run", "{}")).execute().use { response ->
                val body = response.body?.string().orEmpty()
                if (!response.isSuccessful) throw mapError(response.code, body)
                body
            }
        }
        val obj = HerdrJson.parseToJsonElement(text).jsonObject
        return obj["log"]?.jsonPrimitive?.contentOrNull.orEmpty()
    }

    suspend fun daemonUpdateStatus(): DaemonUpdate =
        HerdrJson.decodeFromString(DaemonUpdate.serializer(), execute(request("GET", "v1/daemon/update")))

    /** Installs the newest daemon release on the host; returns its tag. The daemon then restarts. */
    suspend fun runDaemonUpdate(): String {
        // Download + check + swap: past the REST read timeout on a slow host.
        val updateHttp = http.newBuilder()
            .readTimeout(0, TimeUnit.MILLISECONDS)
            .callTimeout(240, TimeUnit.SECONDS)
            .build()
        val text = withContext(Dispatchers.IO) {
            updateHttp.newCall(request("POST", "v1/daemon/update/run", "{}")).execute().use { response ->
                val body = response.body?.string().orEmpty()
                if (!response.isSuccessful) throw mapError(response.code, body)
                body
            }
        }
        return HerdrJson.parseToJsonElement(text).jsonObject["version"]?.jsonPrimitive?.contentOrNull.orEmpty()
    }

    private fun String.url(): String =
        // URLEncoder is form encoding: `+` for spaces. Axum path decoding does
        // not translate it back, so a Core "where" id with spaces became
        // not_found. Percent-encode the path segment properly.
        URLEncoder.encode(this, "UTF-8").replace("+", "%20")
}

data class WorkspacesResponse(
    val revision: Long,
    val seq: Long,
    val workspaces: List<Workspace>,
)

data class PanesResponse(
    val revision: Long,
    val seq: Long,
    val panes: List<Pane>,
)