//! Read endpoints: health, the snapshot and its older partial views.

use super::*;


pub(super) async fn health(State(state): State<AppState>, headers: HeaderMap) -> Response {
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

pub(super) async fn snapshot(State(state): State<AppState>, headers: HeaderMap) -> Response {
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
                let focus = state.core_focus.lock_or_recover().clone();
                let read = state.core_read.lock_or_recover().clone();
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
pub(super) fn stale_snapshot_error() -> Response {
    api_error(
        StatusCode::SERVICE_UNAVAILABLE,
        "daemon_unavailable",
        "herdr is unreachable; the cached snapshot is stale",
    )
}

pub(super) async fn workspaces(State(state): State<AppState>, headers: HeaderMap) -> Response {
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
                let focus = state.core_focus.lock_or_recover().clone();
                let read = state.core_read.lock_or_recover().clone();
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

pub(super) async fn panes(State(state): State<AppState>, headers: HeaderMap) -> Response {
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
                let focus = state.core_focus.lock_or_recover().clone();
                let read = state.core_read.lock_or_recover().clone();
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
