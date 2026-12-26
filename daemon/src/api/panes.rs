//! Endpoints that act on one pane, plus the agent report hook.

use super::*;

/// Record the completion currently visible on a Core pane. Focusing a working
/// pane clears any old mark; focusing a done pane stores its completion
/// identity so only that completion is presented as idle.
fn record_core_read(state: &AppState, terminal: &Value, pane_id: &str) {
    {
        let mut read = state.core_read.lock_or_recover();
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
pub(super) async fn pane_focus(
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
        *state.core_focus.lock_or_recover() = Some(focus);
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

pub(super) async fn pane_input(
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

pub(super) async fn pane_interrupt(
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

pub(super) async fn pane_resize(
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

pub(super) async fn agent_report(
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
