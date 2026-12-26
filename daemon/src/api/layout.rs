//! Creating, closing, renaming and moving tabs and workspaces.

use super::*;

pub(super) async fn tab_create(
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

pub(super) async fn tab_close(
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

pub(super) async fn tab_focus(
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
        *state.core_focus.lock_or_recover() = Some(focus);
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

pub(super) async fn tab_rename(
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

pub(super) async fn workspace_create(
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

pub(super) async fn workspace_rename(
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

pub(super) async fn workspace_close(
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

pub(super) async fn tab_move(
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

pub(super) async fn workspace_move(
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
