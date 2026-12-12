use std::collections::HashMap;
use std::sync::Arc;

use anyhow::Result;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::{get, post};
use axum::Router;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::sync::broadcast;
use tracing::{debug, info, warn};

use crate::auth;
use crate::cache::SessionCache;
use crate::model::{AgentStatus, SemanticEvent, PROTOCOL};
use crate::{AppState, EventBus};

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/v1/health", get(health))
        .route("/v1/snapshot", get(snapshot))
        .route("/v1/workspaces", get(workspaces))
        .route("/v1/panes", get(panes))
        .route("/v1/events", get(events_ws))
        .route("/v1/terminal/{pane_id}", get(terminal_ws))
        .route("/v1/pane/{pane_id}/input", post(pane_input))
        .route("/v1/pane/{pane_id}/focus", post(pane_focus))
        .route("/v1/pane/{pane_id}/interrupt", post(pane_interrupt))
        .route("/v1/pane/{pane_id}/resize", post(pane_resize))
        .route("/v1/agent/report", post(agent_report))
        .route("/v1/tab", post(tab_create))
        .route("/v1/tab/{tab_id}/close", post(tab_close))
        .route("/v1/tab/{tab_id}/focus", post(tab_focus))
        .route("/v1/tab/{tab_id}/rename", post(tab_rename))
        .route("/v1/workspace", post(workspace_create))
        .route("/v1/workspace/{workspace_id}/rename", post(workspace_rename))
        .route("/v1/workspace/{workspace_id}/close", post(workspace_close))
        .route("/v1/tab/{tab_id}/move", post(tab_move))
        .route("/v1/workspace/{workspace_id}/move", post(workspace_move))
        .route("/v1/herdr/update", get(herdr_update_status))
        .route("/v1/herdr/update/run", post(herdr_update_run))
        .route("/v1/daemon/update", get(daemon_update_status))
        .route("/v1/daemon/update/run", post(daemon_update_run))
        .with_state(state)
}

// ---------------------------------------------------------------------------
// Auth
// ---------------------------------------------------------------------------

fn bearer(headers: &HeaderMap) -> Option<String> {
    // Header only. A query-string fallback would defeat the client's effort to
    // keep tokens out of URLs (proxies/logs/crash reports).
    headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|h| h.to_str().ok())
        .and_then(|h| h.strip_prefix("Bearer "))
        .map(str::to_string)
}

fn check_auth(state: &AppState, headers: &HeaderMap) -> Result<(), Response> {
    // No token configured = open loopback daemon. The production path reaches
    // the daemon only through an SSH tunnel (key/password auth at the SSH
    // layer), so a second bearer adds setup friction without stopping any
    // attacker the tunnel doesn't already stop. Set --token only when binding
    // a non-loopback address (enforced at startup).
    let Some(configured) = state.config.token.as_deref() else {
        return Ok(());
    };
    match bearer(headers) {
        Some(presented) if auth::tokens_equal(configured, &presented) => Ok(()),
        _ => Err(api_error(StatusCode::UNAUTHORIZED, "unauthorized", "invalid or missing bearer token")),
    }
}

fn selected_backend(state: &AppState, headers: &HeaderMap) -> crate::config::Backend {
    let backend = headers
        .get("x-herdr-backend")
        .and_then(|value| value.to_str().ok())
        .and_then(crate::config::Backend::from_wire)
        .unwrap_or(state.config.backend);
    if backend == crate::config::Backend::Rex {
        state.rex.ensure_started();
    }
    backend
}

fn core_unavailable(operation: &str, reason: &str) -> Response {
    api_error(
        StatusCode::NOT_IMPLEMENTED,
        "unavailable",
        format!("{operation} is unavailable for herdr-core: {reason}"),
    )
}

fn core_error(error: anyhow::Error) -> Response {
    let message = format!("{error:#}");
    if message.contains("not_found") {
        api_error(StatusCode::NOT_FOUND, "not_found", message)
    } else if message.contains("finished")
        || message.split(|ch: char| !ch.is_alphanumeric() && ch != '_').any(|word| word == "live")
    {
        api_error(StatusCode::CONFLICT, "terminal_state", message)
    } else if message.contains("unavailable") {
        api_error(StatusCode::NOT_IMPLEMENTED, "unavailable", message)
    } else if message.contains("timed out") || message.contains("went idle") {
        api_error(StatusCode::SERVICE_UNAVAILABLE, "daemon_unavailable", message)
    } else if message.contains("cannot connect to herdr-core socket") {
        api_error(StatusCode::SERVICE_UNAVAILABLE, "daemon_unavailable", message)
    } else {
        api_error(StatusCode::BAD_GATEWAY, "core_error", message)
    }
}

fn rex_error(error: anyhow::Error) -> Response {
    let message = format!("{error:#}");
    if message.contains("not_found") {
        api_error(StatusCode::NOT_FOUND, "not_found", message)
    } else if message.contains("daemon_unavailable") || message.contains("cannot connect to rex") {
        api_error(StatusCode::SERVICE_UNAVAILABLE, "daemon_unavailable", message)
    } else if message.contains("timed out") {
        api_error(StatusCode::SERVICE_UNAVAILABLE, "daemon_unavailable", message)
    } else if message.contains("bad_request") {
        api_error(StatusCode::BAD_REQUEST, "bad_request", message)
    } else {
        api_error(StatusCode::BAD_GATEWAY, "rex_error", message)
    }
}

fn api_error(status: StatusCode, code: &str, message: impl Into<String>) -> Response {
    (
        status,
        Json(json!({"error": {"code": code, "message": message.into()}})),
    )
        .into_response()
}

fn herdr_error(e: anyhow::Error) -> Response {
    let msg = format!("{e:#}");
    if msg.contains("pane_not_found") {
        return api_error(StatusCode::NOT_FOUND, "pane_not_found", msg);
    }
    if msg.contains("tab_not_found") {
        return api_error(StatusCode::NOT_FOUND, "tab_not_found", msg);
    }
    if msg.contains("workspace_not_found") {
        return api_error(StatusCode::NOT_FOUND, "workspace_not_found", msg);
    }
    if msg.contains("cannot connect to herdr socket") {
        return api_error(StatusCode::SERVICE_UNAVAILABLE, "daemon_unavailable", msg);
    }
    api_error(StatusCode::BAD_GATEWAY, "herdr_error", msg)
}

// ---------------------------------------------------------------------------
// REST
// ---------------------------------------------------------------------------

async fn health(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(e) = check_auth(&state, &headers) {
        return e;
    }
    if selected_backend(&state, &headers) == crate::config::Backend::Rex {
        let (connected, error) = state.rex.health();
        return (StatusCode::OK, Json(json!({
            "ok": connected, "revision": 0, "seq": 0,
            "uptimeMs": state.started_at.elapsed().as_millis() as i64,
            "protocol": PROTOCOL,
            "herdr": {"version": null, "protocol": null, "binary": "rex"},
            "herdrConnected": connected,
            "backend": "rex",
            "capabilities": {"scroll": "local", "size": "owner", "prelude": "snapshot", "status": "osc7501"},
            "error": error,
        }))).into_response();
    }
    if selected_backend(&state, &headers) == crate::config::Backend::Core {
        return match state.core.call("server.status", json!({})).await {
            Ok(status) => {
                let version = status.get("version").and_then(Value::as_str);
                (StatusCode::OK, Json(json!({
                    "ok": true,
                    "revision": 0,
                    "seq": 0,
                    "uptimeMs": status.get("uptime_ms").and_then(Value::as_i64).unwrap_or(0),
                    "protocol": PROTOCOL,
                    "herdr": {"version":version,"protocol":1,"binary":"herdr-core"},
                    "herdrConnected": true,
                    "error": null,
                }))).into_response()
            }
            Err(error) => (StatusCode::OK, Json(json!({
                "ok":false,"revision":0,"seq":0,"uptimeMs":0,"protocol":PROTOCOL,
                "herdr":{"version":null,"protocol":null,"binary":"herdr-core"},
                "herdrConnected":false,"error":format!("{error:#}"),
            }))).into_response(),
        };
    }
    let (connected, error, version, protocol) = state.cache.health_parts();
    let ok = connected && state.cache.has_snapshot();
    (
        StatusCode::OK,
        Json(json!({
            "ok": ok,
            "revision": state.cache.revision(),
            "seq": state.cache.seq(),
            "uptimeMs": state.started_at.elapsed().as_millis() as i64,
            "protocol": PROTOCOL,
            "herdr": {
                "version": version,
                "protocol": protocol,
                "binary": state.config.herdr_bin,
            },
            "herdrConnected": connected,
            "error": error,
        })),
    )
        .into_response()
}

async fn snapshot(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(e) = check_auth(&state, &headers) {
        return e;
    }
    if selected_backend(&state, &headers) == crate::config::Backend::Rex {
        return match state.rex.snapshot().await {
            Ok(snapshot) => Json(snapshot).into_response(),
            Err(error) => rex_error(error),
        };
    }
    if selected_backend(&state, &headers) == crate::config::Backend::Core {
        return match state.core.snapshot().await {
            Ok(snapshot) => {
                let focus = state.core_focus.lock().ok().and_then(|focus| focus.clone());
                let read = state.core_read.lock().map(|read| read.clone()).unwrap_or_default();
                Json(crate::herdrcore::translate_snapshot(
                    snapshot.seq, &snapshot.terminals, snapshot.version, focus.as_ref(), &read,
                )).into_response()
            }
            Err(error) => core_error(error),
        };
    }
    // /v1/snapshot is the authoritative read. While Herdr's event stream is
    // down the cache may have holes, and a 200 here would let a client clear
    // its stale flag on data the daemon cannot vouch for. Keep the cached
    // frame on screen; report the refetch as unavailable instead.
    if !state.cache.health_parts().0 {
        return stale_snapshot_error();
    }
    match state.cache.snapshot() {
        Some(snapshot) => (StatusCode::OK, Json(snapshot)).into_response(),
        None => api_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "daemon_unavailable",
            "no snapshot yet; herdr is unreachable",
        ),
    }
}

/// The typed response for a refetch attempted while the cache is stale.
fn stale_snapshot_error() -> Response {
    api_error(
        StatusCode::SERVICE_UNAVAILABLE,
        "daemon_unavailable",
        "herdr is unreachable; the cached snapshot is stale",
    )
}

async fn workspaces(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(e) = check_auth(&state, &headers) {
        return e;
    }
    if selected_backend(&state, &headers) == crate::config::Backend::Rex {
        return match state.rex.snapshot().await {
            Ok(snapshot) => Json(json!({"revision":snapshot.revision,"seq":snapshot.seq,"workspaces":snapshot.workspaces})).into_response(),
            Err(error) => rex_error(error),
        };
    }
    if selected_backend(&state, &headers) == crate::config::Backend::Core {
        return match state.core.snapshot().await {
            Ok(core) => {
                let focus = state.core_focus.lock().ok().and_then(|focus| focus.clone());
                let read = state.core_read.lock().map(|read| read.clone()).unwrap_or_default();
                let snapshot = crate::herdrcore::translate_snapshot(
                    core.seq, &core.terminals, core.version, focus.as_ref(), &read,
                );
                Json(json!({"revision":snapshot.revision,"seq":snapshot.seq,"workspaces":snapshot.workspaces})).into_response()
            }
            Err(error) => core_error(error),
        };
    }
    match state.cache.snapshot() {
        Some(snapshot) => (
            StatusCode::OK,
            Json(json!({
                "revision": snapshot.revision,
                "seq": snapshot.seq,
                "workspaces": snapshot.workspaces,
            })),
        )
            .into_response(),
        None => api_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "daemon_unavailable",
            "no snapshot yet; herdr is unreachable",
        ),
    }
}

async fn panes(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(e) = check_auth(&state, &headers) {
        return e;
    }
    if selected_backend(&state, &headers) == crate::config::Backend::Rex {
        return match state.rex.snapshot().await {
            Ok(snapshot) => {
                let panes: Vec<_> = snapshot.workspaces.iter().flat_map(|w| w.tabs.iter()).flat_map(|t| t.panes.iter().cloned()).collect();
                Json(json!({"revision":snapshot.revision,"seq":snapshot.seq,"panes":panes})).into_response()
            }
            Err(error) => rex_error(error),
        };
    }
    if selected_backend(&state, &headers) == crate::config::Backend::Core {
        return match state.core.snapshot().await {
            Ok(core) => {
                let focus = state.core_focus.lock().ok().and_then(|focus| focus.clone());
                let read = state.core_read.lock().map(|read| read.clone()).unwrap_or_default();
                let snapshot = crate::herdrcore::translate_snapshot(
                    core.seq, &core.terminals, core.version, focus.as_ref(), &read,
                );
                let panes: Vec<_> = snapshot.workspaces.iter().flat_map(|workspace| workspace.tabs.iter())
                    .flat_map(|tab| tab.panes.iter().cloned()).collect();
                Json(json!({"revision":snapshot.revision,"seq":snapshot.seq,"panes":panes})).into_response()
            }
            Err(error) => core_error(error),
        };
    }
    match state.cache.snapshot() {
        Some(snapshot) => {
            let panes: Vec<_> = snapshot
                .workspaces
                .iter()
                .flat_map(|w| w.tabs.iter())
                .flat_map(|t| t.panes.iter().cloned())
                .collect();
            (
                StatusCode::OK,
                Json(json!({
                    "revision": snapshot.revision,
                    "seq": snapshot.seq,
                    "panes": panes,
                })),
            )
                .into_response()
        }
        None => api_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "daemon_unavailable",
            "no snapshot yet; herdr is unreachable",
        ),
    }
}

/// Record the completion currently visible on a Core pane. Focusing a working
/// pane clears any old mark; focusing a done pane stores its completion
/// identity so only that completion is presented as idle.
fn record_core_read(state: &AppState, terminal: &Value, pane_id: &str) {
    if let Ok(mut read) = state.core_read.lock() {
        match crate::herdrcore::CoreReadMark::for_terminal(terminal) {
            Some(mark) => {
                read.insert(pane_id.to_owned(), mark);
            }
            None => {
                read.remove(pane_id);
            }
        }
    }
    // Other phones watching this Core daemon must refetch to see the read
    // state; there is no Core-side focus/seen broadcast to relay.
    let _ = state.core_read_changed.send(());
}

/// Focus/read-ack one pane. TUI `tab.focus` activates the tab's last pane,
/// so a split sibling's done state would survive; pane focus targets exactly
/// the pane the client is showing. The cache is refreshed before returning so
/// the app's follow-up snapshot sees idle rather than a stale done.
async fn pane_focus(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(pane_id): Path<String>,
) -> Response {
    if let Err(e) = check_auth(&state, &headers) {
        return e;
    }
    if selected_backend(&state, &headers) == crate::config::Backend::Rex {
        // Read-ack only: Rex focus is shared by every device and never moves.
        state.rex.mark_read(&pane_id);
        return (StatusCode::OK, Json(json!({"ok":true}))).into_response();
    }
    if selected_backend(&state, &headers) == crate::config::Backend::Core {
        let terminals = match state.core.list(false).await {
            Ok(terminals) => terminals,
            Err(error) => return core_error(error),
        };
        let focused = terminals
            .iter()
            .find(|terminal| terminal.get("address").and_then(Value::as_str) == Some(pane_id.as_str()))
            .and_then(|terminal| {
                Some((terminal, crate::herdrcore::CoreFocus::from_terminal(terminal)?))
            });
        let Some((terminal, focus)) = focused else {
            return api_error(StatusCode::NOT_FOUND, "not_found", format!("pane {pane_id} not found"));
        };
        record_core_read(&state, terminal, &focus.pane_id);
        if let Ok(mut current) = state.core_focus.lock() {
            *current = Some(focus);
        }
        return (StatusCode::OK, Json(json!({"ok":true}))).into_response();
    }
    if let Err(error) = state.cache.herdr_client().pane_focus(&pane_id).await {
        return herdr_error(error);
    }
    // The focus RPC marks the server's seen state; refresh the cached snapshot
    // so the app's immediate GET cannot race the status event and return done.
    if tokio::time::timeout(
        std::time::Duration::from_secs(3),
        state.cache.refresh_from_herdr(),
    )
    .await
    .is_err()
    {
        warn!("pane focus succeeded but cache refresh timed out");
    }
    (StatusCode::OK, Json(json!({"ok":true}))).into_response()
}

async fn pane_input(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(pane_id): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    if let Err(e) = check_auth(&state, &headers) {
        return e;
    }
    let encoding = body.get("encoding").and_then(|e| e.as_str()).unwrap_or("utf-8");
    let text = body.get("text").and_then(|t| t.as_str()).unwrap_or("");
    if selected_backend(&state, &headers) == crate::config::Backend::Rex {
        let bytes = match encoding {
            "utf-8" => text.as_bytes().to_vec(),
            "base64" => match base64_decode(text) {
                Ok(bytes) => bytes,
                Err(_) => return api_error(StatusCode::BAD_REQUEST, "bad_request", "text is not valid base64"),
            },
            other => return api_error(StatusCode::BAD_REQUEST, "bad_request", format!("unsupported encoding {other:?}; want utf-8 or base64")),
        };
        return match state.rex.write(&pane_id, &String::from_utf8_lossy(&bytes)).await {
            Ok(()) => (StatusCode::OK, Json(json!({"ok":true}))).into_response(),
            Err(error) => rex_error(error),
        };
    }
    if selected_backend(&state, &headers) == crate::config::Backend::Core {
        let bytes = match encoding {
            "utf-8" => text.as_bytes().to_vec(),
            "base64" => match base64_decode(text) {
                Ok(bytes) => bytes,
                Err(_) => return api_error(StatusCode::BAD_REQUEST, "bad_request", "text is not valid base64"),
            },
            other => return api_error(StatusCode::BAD_REQUEST, "bad_request", format!("unsupported encoding {other:?}; want utf-8 or base64")),
        };
        return match state.core.send_input(&pane_id, &bytes).await {
            Ok(()) => (StatusCode::OK, Json(json!({"ok":true}))).into_response(),
            Err(error) => core_error(error),
        };
    }
    let herdr = state.cache.herdr_client();
    let result = match encoding {
        "utf-8" => herdr.send_text(&pane_id, text).await,
        "base64" => match base64_decode(text) {
            Ok(bytes) => match String::from_utf8(bytes) {
                Ok(decoded) => herdr.send_text(&pane_id, &decoded).await,
                Err(_) => {
                    return api_error(StatusCode::BAD_REQUEST, "bad_request", "base64 payload is not valid UTF-8")
                }
            },
            Err(_) => {
                return api_error(StatusCode::BAD_REQUEST, "bad_request", "text is not valid base64")
            }
        },
        other => {
            return api_error(
                StatusCode::BAD_REQUEST,
                "bad_request",
                format!("unsupported encoding {other:?}; want utf-8 or base64"),
            )
        }
    };
    match result {
        Ok(()) => (StatusCode::OK, Json(json!({"ok": true}))).into_response(),
        Err(e) => herdr_error(e),
    }
}

fn base64_decode(text: &str) -> Result<Vec<u8>> {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD
        .decode(text)
        .map_err(|e| anyhow::anyhow!("bad base64: {e}"))
}

async fn pane_interrupt(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(pane_id): Path<String>,
) -> Response {
    if let Err(e) = check_auth(&state, &headers) {
        return e;
    }
    if selected_backend(&state, &headers) == crate::config::Backend::Rex {
        return match state.rex.write(&pane_id, "\u{3}").await {
            Ok(()) => (StatusCode::OK, Json(json!({"ok":true}))).into_response(),
            Err(error) => rex_error(error),
        };
    }
    if selected_backend(&state, &headers) == crate::config::Backend::Core {
        return match state.core.key(&pane_id, &["ctrl+c"]).await {
            Ok(_) => (StatusCode::OK, Json(json!({"ok":true}))).into_response(),
            Err(error) => core_error(error),
        };
    }
    match state.cache.herdr_client().send_keys(&pane_id, &["ctrl+c".to_string()]).await {
        Ok(()) => (StatusCode::OK, Json(json!({"ok": true}))).into_response(),
        Err(e) => herdr_error(e),
    }
}

async fn pane_resize(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(pane_id): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    if let Err(e) = check_auth(&state, &headers) {
        return e;
    }
    let cols = body.get("cols").and_then(|c| c.as_u64()).unwrap_or(0) as u32;
    let rows = body.get("rows").and_then(|r| r.as_u64()).unwrap_or(0) as u32;
    if cols == 0 || rows == 0 {
        return api_error(StatusCode::BAD_REQUEST, "bad_request", "cols and rows must be greater than 0");
    }
    if selected_backend(&state, &headers) == crate::config::Backend::Rex {
        return match state.rex.resize(&pane_id, cols, rows).await {
            Ok(()) => (StatusCode::OK, Json(json!({"ok":true}))).into_response(),
            Err(error) => rex_error(error),
        };
    }
    if selected_backend(&state, &headers) == crate::config::Backend::Core {
        return match state.core.resize(&pane_id, cols.min(u16::MAX as u32) as u16, rows.min(u16::MAX as u32) as u16).await {
            Ok(()) => (StatusCode::OK, Json(json!({"ok":true}))).into_response(),
            Err(error) => core_error(error),
        };
    }
    // A short-lived control child applies the geometry, then releases.
    let herdr = state.cache.herdr_client().clone();
    let pane = pane_id.clone();
    let task = tokio::spawn(async move {
        let mut child =
            crate::herdr::terminal::TerminalChild::spawn(&herdr, &pane, false, cols, rows).await?;
        // Wait for the child's first frame so the resize lands before we release.
        let landed = tokio::time::timeout(std::time::Duration::from_secs(5), child.next_record()).await;
        child.send_release().await?;
        child.kill().await;
        match landed
            .map_err(|_| anyhow::anyhow!("timed out waiting for the resized frame"))?
            .map_err(|e| anyhow::anyhow!("resize attach failed: {e:#}"))?
        {
            Some(crate::herdr::terminal::ChildRecord::Frame(_)) => Ok::<(), anyhow::Error>(()),
            Some(crate::herdr::terminal::ChildRecord::Closed(reason)) => {
                anyhow::bail!("resize attach closed: {reason}")
            }
            None => anyhow::bail!("resize attach ended without a frame"),
        }
    });
    match task.await {
        Ok(Ok(())) => (StatusCode::OK, Json(json!({"ok": true}))).into_response(),
        Ok(Err(e)) => herdr_error(e),
        Err(e) => api_error(StatusCode::INTERNAL_SERVER_ERROR, "resize_failed", format!("{e}")),
    }
}

async fn agent_report(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if let Err(e) = check_auth(&state, &headers) {
        return e;
    }
    if selected_backend(&state, &headers) == crate::config::Backend::Rex {
        return api_error(StatusCode::NOT_IMPLEMENTED, "unavailable", "Rex programs report status with OSC 7501");
    }
    if selected_backend(&state, &headers) == crate::config::Backend::Core {
        return core_unavailable("agent.report", "herdr-core exposes program-reported status but no custom status report method");
    }
    let Some(pane_id) = body.get("paneId").and_then(|v| v.as_str()) else {
        return api_error(StatusCode::BAD_REQUEST, "bad_request", "missing paneId");
    };
    let status = body
        .get("status")
        .and_then(|v| v.as_str());
    let status = AgentStatus::from_wire(status);
    let Some(agent) = body.get("agent").and_then(|v| v.as_str()) else {
        return api_error(StatusCode::BAD_REQUEST, "bad_request", "missing agent");
    };
    let message = body.get("message").and_then(|v| v.as_str());
    let source = body.get("source").and_then(|v| v.as_str()).unwrap_or("custom:herdr-mobile");
    match state
        .cache
        .herdr_client()
        .report_agent(pane_id, source, Some(agent), status.as_wire(), message)
        .await
    {
        Ok(()) => (StatusCode::OK, Json(json!({"ok": true}))).into_response(),
        Err(e) => {
            let msg = format!("{e:#}");
            if msg.contains("pane_not_found") || msg.contains("not found") {
                (
                    StatusCode::NOT_FOUND,
                    Json(json!({"ok": false, "error": {"code": "pane_not_found", "message": msg}})),
                )
                    .into_response()
            } else {
                herdr_error(e)
            }
        }
    }
}

async fn tab_create(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if let Err(e) = check_auth(&state, &headers) {
        return e;
    }
    let Some(workspace_id) = body.get("workspaceId").and_then(|v| v.as_str()) else {
        return api_error(StatusCode::BAD_REQUEST, "bad_request", "missing workspaceId");
    };
    let label = body.get("label").and_then(|v| v.as_str());
    // Never steal host focus unless the caller asks: another device creating a
    // tab must not move the desktop's keyboard focus.
    let focus = body.get("focus").and_then(|v| v.as_bool()).unwrap_or(false);
    if selected_backend(&state, &headers) == crate::config::Backend::Rex {
        return match state.rex.create_tab(workspace_id, label, focus).await {
            Ok(tab_id) => (StatusCode::OK, Json(json!({"ok":true,"tabId":tab_id}))).into_response(),
            Err(error) => rex_error(error),
        };
    }
    if selected_backend(&state, &headers) == crate::config::Backend::Core {
        return match state.core.create_tab(workspace_id, label).await {
            Ok(tab_id) => (StatusCode::OK, Json(json!({"ok":true,"tabId":tab_id}))).into_response(),
            Err(error) => core_error(error),
        };
    }
    match state.cache.herdr_client().tab_create(workspace_id, label, focus).await {
        Ok(tab_id) => (StatusCode::OK, Json(json!({"ok": true, "tabId": tab_id}))).into_response(),
        Err(e) => herdr_error(e),
    }
}

async fn tab_close(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(tab_id): Path<String>,
) -> Response {
    if let Err(e) = check_auth(&state, &headers) {
        return e;
    }
    if selected_backend(&state, &headers) == crate::config::Backend::Rex {
        let result = async {
            let conn = state.rex.conn().await?;
            let session = state.rex.session_of_window(&conn, &tab_id).await?;
            conn.call("session.close_window", json!({"session_id": session, "window_id": tab_id})).await
        }.await;
        return match result { Ok(_) => (StatusCode::OK, Json(json!({"ok":true}))).into_response(), Err(error) => rex_error(error) };
    }
    if selected_backend(&state, &headers) == crate::config::Backend::Core {
        return match state.core.close_tab(&tab_id).await {
            Ok(()) => (StatusCode::OK, Json(json!({"ok":true}))).into_response(),
            Err(error) => core_error(error),
        };
    }
    match state.cache.herdr_client().tab_close(&tab_id).await {
        Ok(()) => (StatusCode::OK, Json(json!({"ok": true}))).into_response(),
        Err(e) => herdr_error(e),
    }
}

async fn tab_focus(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(tab_id): Path<String>,
) -> Response {
    if let Err(e) = check_auth(&state, &headers) {
        return e;
    }
    if selected_backend(&state, &headers) == crate::config::Backend::Rex {
        // Rex focus is shared by every device: the phone never moves it.
        return (StatusCode::OK, Json(json!({"ok":true}))).into_response();
    }
    if selected_backend(&state, &headers) == crate::config::Backend::Core {
        // Core has no global focus. Keep the focused terminal in the daemon so
        // snapshots carry workspace/tab/pane focus for this client.
        let terminals = match state.core.list(false).await {
            Ok(terminals) => terminals,
            Err(error) => return core_error(error),
        };
        let focused = terminals
            .iter()
            .find(|terminal| {
                crate::herdrcore::tab_id_of(terminal).as_deref() == Some(tab_id.as_str())
            })
            .and_then(|terminal| {
                Some((terminal, crate::herdrcore::CoreFocus::from_terminal(terminal)?))
            });
        let Some((_terminal, focus)) = focused else {
            return api_error(StatusCode::NOT_FOUND, "not_found", format!("tab {tab_id} not found"));
        };
        // Tab focus is navigation only; only the explicit pane focus is a
        // read-ack (a tab may be activated without the pane attaching).
        if let Ok(mut current) = state.core_focus.lock() {
            *current = Some(focus);
        }
        return (StatusCode::OK, Json(json!({"ok":true}))).into_response();
    }
    match state.cache.herdr_client().tab_focus(&tab_id).await {
        Ok(()) => {
            let _ = tokio::time::timeout(
                std::time::Duration::from_secs(3),
                state.cache.refresh_from_herdr(),
            )
            .await;
            (StatusCode::OK, Json(json!({"ok": true}))).into_response()
        }
        Err(e) => herdr_error(e),
    }
}

async fn tab_rename(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(tab_id): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    if let Err(e) = check_auth(&state, &headers) {
        return e;
    }
    let Some(label) = body.get("label").and_then(|v| v.as_str()).map(str::trim) else {
        return api_error(StatusCode::BAD_REQUEST, "bad_request", "missing label");
    };
    if label.is_empty() {
        return api_error(StatusCode::BAD_REQUEST, "bad_request", "label must not be blank");
    }
    if selected_backend(&state, &headers) == crate::config::Backend::Rex {
        let result = async {
            let conn = state.rex.conn().await?;
            let session = state.rex.session_of_window(&conn, &tab_id).await?;
            conn.call("session.set_window_label", json!({"session_id": session, "window_id": tab_id, "label": label})).await
        }.await;
        return match result { Ok(_) => (StatusCode::OK, Json(json!({"ok":true}))).into_response(), Err(error) => rex_error(error) };
    }
    if selected_backend(&state, &headers) == crate::config::Backend::Core {
        return match state.core.rename_tab(&tab_id, label).await {
            Ok(()) => (StatusCode::OK, Json(json!({"ok":true}))).into_response(),
            Err(error) => core_error(error),
        };
    }
    match state.cache.herdr_client().tab_rename(&tab_id, label).await {
        Ok(()) => (StatusCode::OK, Json(json!({"ok": true}))).into_response(),
        Err(e) => herdr_error(e),
    }
}

async fn workspace_create(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if let Err(e) = check_auth(&state, &headers) {
        return e;
    }
    let label = body.get("label").and_then(|v| v.as_str()).map(str::trim).filter(|l| !l.is_empty());
    let cwd = body.get("cwd").and_then(|v| v.as_str()).map(str::trim).filter(|c| !c.is_empty());
    // Tests and scripted clients create workspaces without stealing the
    // desktop Herdr's focus; the app keeps the default (focus).
    let focus = body.get("focus").and_then(|v| v.as_bool()).unwrap_or(true);
    if selected_backend(&state, &headers) == crate::config::Backend::Rex {
        return match state.rex.create_workspace(label, cwd).await {
            Ok(workspace_id) => (StatusCode::OK, Json(json!({"ok":true,"workspaceId":workspace_id}))).into_response(),
            Err(error) => rex_error(error),
        };
    }
    if selected_backend(&state, &headers) == crate::config::Backend::Core {
        return match state.core.create_workspace(label, cwd).await {
            Ok(workspace_id) => (StatusCode::OK, Json(json!({"ok":true,"workspaceId":workspace_id}))).into_response(),
            Err(error) => core_error(error),
        };
    }
    match state.cache.herdr_client().workspace_create(label, cwd, focus).await {
        Ok(workspace_id) => (StatusCode::OK, Json(json!({"ok": true, "workspaceId": workspace_id}))).into_response(),
        Err(e) => herdr_error(e),
    }
}

async fn workspace_rename(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(workspace_id): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    if let Err(e) = check_auth(&state, &headers) {
        return e;
    }
    let Some(label) = body.get("label").and_then(|v| v.as_str()).map(str::trim) else {
        return api_error(StatusCode::BAD_REQUEST, "bad_request", "missing label");
    };
    if label.is_empty() {
        return api_error(StatusCode::BAD_REQUEST, "bad_request", "label must not be blank");
    }
    if selected_backend(&state, &headers) == crate::config::Backend::Rex {
        return match state.rex.call("session.set_label", json!({"session_id": workspace_id, "label": label})).await {
            Ok(_) => (StatusCode::OK, Json(json!({"ok":true}))).into_response(),
            Err(error) => rex_error(error),
        };
    }
    if selected_backend(&state, &headers) == crate::config::Backend::Core {
        return match state.core.rename_workspace(&workspace_id, label).await {
            Ok(()) => (StatusCode::OK, Json(json!({"ok":true}))).into_response(),
            Err(error) => core_error(error),
        };
    }
    match state.cache.herdr_client().workspace_rename(&workspace_id, label).await {
        Ok(()) => (StatusCode::OK, Json(json!({"ok": true}))).into_response(),
        Err(e) => herdr_error(e),
    }
}

async fn workspace_close(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(workspace_id): Path<String>,
) -> Response {
    if let Err(e) = check_auth(&state, &headers) {
        return e;
    }
    if selected_backend(&state, &headers) == crate::config::Backend::Rex {
        return match state.rex.call("session.destroy", json!({"session_id": workspace_id})).await {
            Ok(_) => (StatusCode::OK, Json(json!({"ok":true}))).into_response(),
            Err(error) => rex_error(error),
        };
    }
    if selected_backend(&state, &headers) == crate::config::Backend::Core {
        return match state.core.close_workspace(&workspace_id).await {
            Ok(()) => (StatusCode::OK, Json(json!({"ok":true}))).into_response(),
            Err(error) => core_error(error),
        };
    }
    match state.cache.herdr_client().workspace_close(&workspace_id).await {
        Ok(()) => (StatusCode::OK, Json(json!({"ok": true}))).into_response(),
        Err(e) => herdr_error(e),
    }
}

async fn tab_move(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(tab_id): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    if let Err(e) = check_auth(&state, &headers) {
        return e;
    }
    let Some(insert_index) = body.get("insertIndex").and_then(|v| v.as_i64()) else {
        return api_error(StatusCode::BAD_REQUEST, "bad_request", "missing insertIndex");
    };
    if selected_backend(&state, &headers) == crate::config::Backend::Rex {
        return match state.rex.move_window(&tab_id, insert_index).await {
            Ok(()) => (StatusCode::OK, Json(json!({"ok":true}))).into_response(),
            Err(error) => rex_error(error),
        };
    }
    if selected_backend(&state, &headers) == crate::config::Backend::Core {
        return match state.core.move_tab(&tab_id, insert_index).await {
            Ok(()) => (StatusCode::OK, Json(json!({"ok":true}))).into_response(),
            Err(error) => core_error(error),
        };
    }
    match state.cache.herdr_client().tab_move(&tab_id, insert_index).await {
        Ok(ordered) => {
            state.cache.apply_tab_order(&tab_id, &ordered);
            (StatusCode::OK, Json(json!({"ok": true}))).into_response()
        }
        Err(e) => herdr_error(e),
    }
}

async fn workspace_move(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(workspace_id): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    if let Err(e) = check_auth(&state, &headers) {
        return e;
    }
    let Some(insert_index) = body.get("insertIndex").and_then(|v| v.as_i64()) else {
        return api_error(StatusCode::BAD_REQUEST, "bad_request", "missing insertIndex");
    };
    if selected_backend(&state, &headers) == crate::config::Backend::Rex {
        return match state.rex.move_session(&workspace_id, insert_index).await {
            Ok(()) => (StatusCode::OK, Json(json!({"ok":true}))).into_response(),
            Err(error) => rex_error(error),
        };
    }
    if selected_backend(&state, &headers) == crate::config::Backend::Core {
        return match state.core.move_workspace(&workspace_id, insert_index).await {
            Ok(()) => (StatusCode::OK, Json(json!({"ok":true}))).into_response(),
            Err(error) => core_error(error),
        };
    }
    match state.cache.herdr_client().workspace_move(&workspace_id, insert_index).await {
        Ok(ordered) => {
            state.cache.apply_workspace_order(&ordered);
            (StatusCode::OK, Json(json!({"ok": true}))).into_response()
        }
        Err(e) => herdr_error(e),
    }
}

async fn herdr_update_status(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(e) = check_auth(&state, &headers) {
        return e;
    }
    if selected_backend(&state, &headers) == crate::config::Backend::Core {
        return core_unavailable("herdr.update", "the TUI updater does not manage herdr-core or herdr-app");
    }
    // Fresh check on demand (network failure still returns a body with error
    // so the client can show "check failed" instead of spinning forever).
    let status = state.updater.status().await;
    (
        StatusCode::OK,
        Json(json!({
            "currentVersion": status.current_version,
            "latestVersion": status.latest_version,
            "upToDate": status.up_to_date,
            "running": status.running,
            "error": status.last_error,
            "lastCheckedAt": status.last_checked_at,
        })),
    )
        .into_response()
}

async fn herdr_update_run(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(e) = check_auth(&state, &headers) {
        return e;
    }
    if selected_backend(&state, &headers) == crate::config::Backend::Core {
        return core_unavailable("herdr.update.run", "the TUI updater does not manage herdr-core or herdr-app");
    }
    match state.updater.run_update().await {
        Ok(log) => (StatusCode::OK, Json(json!({"ok": true, "log": log}))).into_response(),
        Err(e) => api_error(StatusCode::BAD_GATEWAY, "update_failed", format!("{e:#}")),
    }
}

/// This daemon's release and the newest one it can update itself to.
async fn daemon_update_status(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(e) = check_auth(&state, &headers) {
        return e;
    }
    let status = state.self_updater.status().await;
    (
        StatusCode::OK,
        Json(json!({
            "currentVersion": status.current,
            "latestVersion": status.latest,
            "updateAvailable": status.update_available,
            "supervised": status.supervised,
            "error": status.error,
        })),
    )
        .into_response()
}

/// Installs the newest release over this binary; the daemon then exits and
/// systemd starts the new one.
async fn daemon_update_run(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(e) = check_auth(&state, &headers) {
        return e;
    }
    match state.self_updater.run().await {
        Ok(version) => (StatusCode::OK, Json(json!({"ok": true, "version": version, "restarting": true}))).into_response(),
        Err(e) => api_error(StatusCode::CONFLICT, "daemon_update_failed", format!("{e:#}")),
    }
}

// ---------------------------------------------------------------------------
// Events WebSocket
// ---------------------------------------------------------------------------

async fn events_ws(
    State(state): State<AppState>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    if let Err(e) = check_auth(&state, &headers) {
        return e;
    }
    if selected_backend(&state, &headers) == crate::config::Backend::Rex {
        let rex = state.rex.clone();
        return ws.on_upgrade(move |socket| serve_rex_events(socket, rex));
    }
    if selected_backend(&state, &headers) == crate::config::Backend::Core {
        return ws.on_upgrade(move |socket| {
            serve_core_events(
                socket,
                state.core.clone(),
                state.core_read_changed.subscribe(),
            )
        });
    }
    ws.on_upgrade(move |socket| serve_events(socket, state.bus.clone(), state.cache.clone()))
}

async fn serve_events(socket: WebSocket, bus: Arc<EventBus>, cache: Arc<SessionCache>) {
    let (mut sink, mut stream) = socket.split();
    // Subscribe before computing/sending the cursor. The old order sent ready
    // and then subscribed, so an event published in that window was in neither
    // the cursor nor the receiver and the client never saw it.
    let (cursor, mut rx) = bus.subscribe_with_cursor();
    let ready = SemanticEvent {
        // Use the cursor captured with the subscription, not a second read:
        // an event published in between would be announced by `ready` and
        // then delivered again, ahead of the client's fold.
        seq: cursor,
        kind: "stream.ready".to_string(),
        at: crate::cache::now_rfc3339(),
        workspace_id: None,
        tab_id: None,
        pane_id: None,
        status: None,
        label: None,
        message: None,
        revision: Some(cache.revision()),
        detail: None,
    };
    if sink.send(Message::Text(serde_json::to_string(&ready).unwrap().into())).await.is_err() {
        return;
    }
    info!("events subscriber connected");
    let mut last_seq: i64 = ready.seq;
    loop {
        tokio::select! {
            event = rx.recv() => {
                match event {
                    Ok(event) => {
                        last_seq = last_seq.max(event.seq);
                        let text = match serde_json::to_string(&event) {
                            Ok(text) => text,
                            Err(e) => {
                                warn!("cannot encode semantic event: {e}");
                                continue;
                            }
                        };
                        if sink.send(Message::Text(text.into())).await.is_err() {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(n)) => {
                        // We dropped events this subscriber never saw: force a refetch.
                        // Per-connection seq (last seen + 1), NOT the global cursor:
                        // minting globally makes healthy subscribers see a skip and
                        // refetch too — one slow phone storms everyone.
                        warn!("events subscriber lagged {n}; forcing snapshot refetch");
                        let required = SemanticEvent {
                            seq: last_seq + 1,
                            kind: "snapshot.required".to_string(),
                            at: crate::cache::now_rfc3339(),
                            workspace_id: None, tab_id: None, pane_id: None,
                            status: None, label: None, message: None,
                            revision: Some(cache.revision()),
                            detail: None,
                        };
                        if sink.send(Message::Text(serde_json::to_string(&required).unwrap().into())).await.is_err() {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
            msg = stream.next() => {
                match msg {
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Ok(_)) => {
                        // The events socket is server-to-client; ignore client frames.
                        debug!("ignoring client frame on events socket");
                    }
                    Some(Err(_)) => break,
                }
            }
        }
    }
    info!("events subscriber disconnected");
}

async fn serve_core_events(
    socket: WebSocket,
    core: crate::herdrcore::CoreClient,
    mut read_changed: tokio::sync::broadcast::Receiver<()>,
) {
    let mut subscription = match core.subscribe().await {
        Ok(subscription) => subscription,
        Err(error) => {
            warn!("cannot subscribe to herdr-core events: {error:#}");
            return;
        }
    };
    let mut locations = crate::herdrcore::locations(&subscription.initial.terminals);
    let mut cursor = crate::herdrcore::CoreEventCursor::new(subscription.initial.seq);
    let (mut sink, mut stream) = socket.split();
    let ready = SemanticEvent {
        seq: cursor.seq(),
        kind: "stream.ready".to_owned(),
        at: crate::cache::now_rfc3339(),
        workspace_id: None,
        tab_id: None,
        pane_id: None,
        status: None,
        label: None,
        message: None,
        revision: Some(cursor.seq()),
        detail: None,
    };
    if sink.send(Message::Text(serde_json::to_string(&ready).unwrap().into())).await.is_err() {
        return;
    }
    loop {
        tokio::select! {
            notification = subscription.next() => {
                let Some(notification) = (match notification { Ok(value) => value, Err(error) => {
                    warn!("herdr-core event stream failed: {error:#}");
                    break;
                }}) else { break; };
                match notification.get("method").and_then(Value::as_str).unwrap_or("") {
                    "event" => {
                        let event_type = notification.pointer("/params/type").and_then(Value::as_str).unwrap_or("");
                        if matches!(event_type, "created" | "removed" | "finished" | "lost" | "restarted" | "labels") {
                            if let Ok(snapshot) = core.snapshot().await {
                                locations = crate::herdrcore::locations(&snapshot.terminals);
                            }
                        }
                        if let Some(event) = crate::herdrcore::translate_event(&notification, &locations) {
                            if !cursor.observe(event.seq) {
                                continue;
                            }
                            if sink.send(Message::Text(serde_json::to_string(&event).unwrap().into())).await.is_err() {
                                break;
                            }
                        }
                    }
                    "missed" => {
                        match core.snapshot().await {
                            Ok(snapshot) => {
                                locations = crate::herdrcore::locations(&snapshot.terminals);
                                cursor.resync(snapshot.seq);
                                let ready = SemanticEvent {
                                    seq: cursor.seq(), kind:"stream.ready".to_owned(), at:crate::cache::now_rfc3339(),
                                    workspace_id:None, tab_id:None, pane_id:None, status:None,
                                    label:None, message:None, revision:Some(cursor.seq()), detail:None,
                                };
                                if sink.send(Message::Text(serde_json::to_string(&ready).unwrap().into())).await.is_err() {
                                    break;
                                }
                            }
                            Err(error) => {
                                // Staying open would leave the client showing
                                // a state with a known hole; close so it
                                // reconnects and bootstraps a fresh snapshot.
                                warn!("cannot resnapshot herdr-core after missed events: {error:#}; closing stream");
                                break;
                            }
                        }
                    }
                    _ => {}
                }
            }
            changed = read_changed.recv() => {
                match changed {
                    Ok(()) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                        let required = SemanticEvent {
                            // snapshot.required is handled before the seq check
                            // by SnapshotReducer, so reusing the cursor avoids
                            // minting a sequence that collides with Core.
                            seq: cursor.seq(),
                            kind: "snapshot.required".to_owned(),
                            at: crate::cache::now_rfc3339(),
                            workspace_id: None,
                            tab_id: None,
                            pane_id: None,
                            status: None,
                            label: None,
                            message: None,
                            revision: Some(cursor.seq()),
                            detail: None,
                        };
                        if sink
                            .send(Message::Text(
                                serde_json::to_string(&required).unwrap().into(),
                            ))
                            .await
                            .is_err()
                        {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
            message = stream.next() => {
                match message {
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Ok(_)) => debug!("ignoring client frame on core events socket"),
                    Some(Err(_)) => break,
                }
            }
        }
    }
}

/// `/v1/events` for the Rex backend: the hub's sequence, with the same
/// ready/lag contract as the Herdr stream.
async fn serve_rex_events(socket: WebSocket, rex: crate::rex::RexBackend) {
    let (mut sink, mut stream) = socket.split();
    let (cursor, mut rx) = rex.subscribe_with_cursor();
    let event = |seq: i64, kind: &str| SemanticEvent {
        seq,
        kind: kind.to_owned(),
        at: crate::cache::now_rfc3339(),
        workspace_id: None, tab_id: None, pane_id: None,
        status: None, label: None, message: None,
        revision: Some(seq),
        detail: None,
    };
    if sink.send(Message::Text(serde_json::to_string(&event(cursor, "stream.ready")).unwrap().into())).await.is_err() {
        return;
    }
    let mut last_seq = cursor;
    loop {
        tokio::select! {
            next = rx.recv() => match next {
                Ok(next) => {
                    last_seq = last_seq.max(next.seq);
                    let Ok(text) = serde_json::to_string(&next) else { continue };
                    if sink.send(Message::Text(text.into())).await.is_err() {
                        break;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(n)) => {
                    warn!("rex events subscriber lagged {n}; forcing snapshot refetch");
                    let required = event(last_seq + 1, "snapshot.required");
                    if sink.send(Message::Text(serde_json::to_string(&required).unwrap().into())).await.is_err() {
                        break;
                    }
                }
                Err(broadcast::error::RecvError::Closed) => break,
            },
            message = stream.next() => match message {
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                Some(Ok(_)) => {}
            },
        }
    }
}

// ---------------------------------------------------------------------------
// Terminal WebSocket
// ---------------------------------------------------------------------------

async fn terminal_ws(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    Path(pane_id): Path<String>,
    ws: WebSocketUpgrade,
) -> Response {
    if let Err(e) = check_auth(&state, &headers) {
        return e;
    }
    if selected_backend(&state, &headers) == crate::config::Backend::Rex {
        let cols = query.get("cols").and_then(|value| value.parse::<u32>().ok()).unwrap_or(90).clamp(20, 400);
        let rows = query.get("rows").and_then(|value| value.parse::<u32>().ok()).unwrap_or(30).clamp(5, 200);
        let history = query
            .get("history")
            .and_then(|value| value.parse::<usize>().ok())
            .unwrap_or(crate::rex::terminal::DEFAULT_HISTORY_ROWS)
            .clamp(0, 1_000_000);
        let snapshot_ok = query.get("prelude").map(|value| value == "snapshot").unwrap_or(false);
        let compress = query.get("compress").map(|value| value == "zstd").unwrap_or(false);
        let side_images = query.get("images").map(|value| value == "webp").unwrap_or(false);
        let rex = state.rex.clone();
        let block = pane_id.clone();
        return ws.on_upgrade(move |socket| async move {
            if let Err(error) = crate::rex::terminal::bridge(socket, rex, block.clone(), cols, rows, history, snapshot_ok, compress, side_images).await {
                warn!("rex terminal bridge for {block} ended: {error:#}");
            }
        });
    }
    if selected_backend(&state, &headers) == crate::config::Backend::Core {
        let cols = query.get("cols").and_then(|value| value.parse::<u32>().ok()).unwrap_or(90).clamp(20, 400);
        let rows = query.get("rows").and_then(|value| value.parse::<u32>().ok()).unwrap_or(30).clamp(5, 200);
        let core = state.core.clone();
        let address = pane_id.clone();
        // Attaching the terminal is the app's focus signal on core: update the
        // daemon focus so the next snapshot marks the right workspace/tab/pane.
        if let Ok(terminals) = core.list(false).await {
            if let Some((_terminal, focus)) = terminals
                .iter()
                .find(|terminal| {
                    terminal.get("address").and_then(|v| v.as_str()) == Some(address.as_str())
                })
                .and_then(|terminal| {
                    Some((terminal, crate::herdrcore::CoreFocus::from_terminal(terminal)?))
                })
            {
                // Do NOT mark read here: the WebSocket may still fail to
                // attach. The app's explicit pane-scoped focus is the ack.
                if let Ok(mut current) = state.core_focus.lock() {
                    *current = Some(focus);
                }
            }
        }
        return ws.on_upgrade(move |socket| async move {
            if let Err(error) = crate::herdrcore::terminal::bridge(socket, core, address.clone(), cols, rows, 2000).await {
                warn!("herdr-core terminal bridge for {address} ended: {error:#}");
            }
        });
    }
    let cols = query.get("cols").and_then(|c| c.parse::<u32>().ok()).unwrap_or(90).clamp(20, 400);
    let rows = query.get("rows").and_then(|r| r.parse::<u32>().ok()).unwrap_or(30).clamp(5, 200);
    let takeover = query.get("takeover").map(|t| t == "true").unwrap_or(false);
    // Viewport to hand back to Herdr on detach, so the pane does not keep the phone's
    // narrow grid after we go away. No hardcoded fallback here: when the client sends
    // nothing, the bridge learns the pane's own layout from Herdr at attach time.
    // `restore_cols=0` disables the restore.
    let restore = match (
        query.get("restore_cols").and_then(|c| c.parse::<u32>().ok()),
        query.get("restore_rows").and_then(|r| r.parse::<u32>().ok()),
    ) {
        // Keep the explicit disable distinct from "no client opinion": the
        // bridge learns the tab layout only for None, and treats Some((0,_))
        // as "do not restore".
        (Some(0), _) => Some((0, 0)),
        (Some(c), Some(r)) if c > 0 && r > 0 => Some((c.min(400), r.min(200))),
        _ => None,
    };
    let terminals = state.terminals.clone();
    ws.on_upgrade(move |socket| async move {
        if let Err(e) = terminals.bridge(socket, pane_id.clone(), takeover, cols, rows, restore).await {
            warn!("terminal bridge for {pane_id} ended: {e:#}");
        }
    })
}

#[cfg(test)]
mod core_unavailable_tests {
    use super::*;

    #[tokio::test]
    async fn core_error_live_substring_does_not_mean_terminal_is_live() {
        // "deliver" contains "live"; free-text substring matching turned a
        // transport failure into HTTP 409 and the client retried it wrongly.
        let response = core_error(anyhow::anyhow!("failed to deliver input"));
        assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
    }

    #[tokio::test]
    async fn stale_snapshot_refetch_is_unavailable_not_200() {
        // The daemon must not vouch for a cache with holes. A client refetching
        // after snapshot.required has to keep its stale flag until Herdr is
        // back; the old 200 let it claim CONNECTED from old data.
        let response = stale_snapshot_error();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let value: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(
            value.pointer("/error/code").and_then(Value::as_str),
            Some("daemon_unavailable")
        );
        assert!(
            value
                .pointer("/error/message")
                .and_then(Value::as_str)
                .unwrap()
                .contains("stale")
        );
    }

    #[tokio::test]
    async fn core_unavailable_is_a_typed_501_response() {
        // Regression for bug class #8: unsupported core operations must reach
        // the app as an explicit unavailable error, never a fake success.
        let response = core_unavailable("herdr.update", "not managed by the TUI updater");
        assert_eq!(response.status(), StatusCode::NOT_IMPLEMENTED);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let value: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(value.pointer("/error/code").and_then(Value::as_str), Some("unavailable"));
        assert!(value.pointer("/error/message").and_then(Value::as_str).unwrap().contains("herdr.update"));
    }
}
