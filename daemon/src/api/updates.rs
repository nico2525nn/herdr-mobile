//! Herdr and daemon self-update endpoints.

use super::*;

pub(super) async fn herdr_update_status(State(state): State<AppState>, headers: HeaderMap) -> Response {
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

pub(super) async fn herdr_update_run(State(state): State<AppState>, headers: HeaderMap) -> Response {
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
pub(super) async fn daemon_update_status(State(state): State<AppState>, headers: HeaderMap) -> Response {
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
pub(super) async fn daemon_update_run(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(e) = check_auth(&state, &headers) {
        return e;
    }
    match state.self_updater.run().await {
        Ok(version) => (StatusCode::OK, Json(json!({"ok": true, "version": version, "restarting": true}))).into_response(),
        Err(e) => api_error(StatusCode::CONFLICT, "daemon_update_failed", format!("{e:#}")),
    }
}
