use crate::sync::MutexExt;
use std::collections::HashMap;
use std::sync::Arc;

use anyhow::Result;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::{get, post};
use axum::Router;
use serde_json::{json, Value};
use tokio::sync::broadcast;
use tracing::{info, warn};

use crate::auth;
use crate::cache::SessionCache;
use crate::model::{AgentStatus, SemanticEvent, PROTOCOL};
use crate::{AppState, EventBus};

mod reads;
mod panes;
mod layout;
mod updates;
mod streams;

use reads::{health, snapshot, workspaces, panes};
use panes::{pane_focus, pane_input, pane_interrupt, pane_resize, agent_report};
use layout::{tab_create, tab_close, tab_focus, tab_rename, workspace_create, workspace_rename, workspace_close, tab_move, workspace_move};
use updates::{herdr_update_status, herdr_update_run, daemon_update_status, daemon_update_run};
use streams::{events_ws, terminal_ws};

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

// The error is the response a handler returns as is; boxing it buys nothing.
#[allow(clippy::result_large_err)]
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
    } else if message.contains("timed out") || message.contains("went idle") || message.contains("cannot connect to herdr-core socket") {
        api_error(StatusCode::SERVICE_UNAVAILABLE, "daemon_unavailable", message)
    } else {
        api_error(StatusCode::BAD_GATEWAY, "core_error", message)
    }
}

fn rex_error(error: anyhow::Error) -> Response {
    let message = format!("{error:#}");
    if message.contains("not_found") {
        api_error(StatusCode::NOT_FOUND, "not_found", message)
    } else if message.contains("daemon_unavailable") || message.contains("cannot connect to rex") || message.contains("timed out") {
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

#[cfg(test)]
mod core_unavailable_tests {
    use super::reads::stale_snapshot_error;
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
