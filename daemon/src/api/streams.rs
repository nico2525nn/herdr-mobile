//! The websockets: `/v1/events` per backend and `/v1/terminal/{pane}`.

use super::*;

use futures_util::stream::SplitSink;
use futures_util::{SinkExt, StreamExt};

use crate::herdrcore::{self, CoreClient, CoreEventCursor};


pub(super) async fn events_ws(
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

/// The phone's end of an events socket. Its methods return `false` once the
/// phone is gone.
struct EventSink(SplitSink<WebSocket, Message>);

impl EventSink {
    async fn send(&mut self, event: &SemanticEvent) -> bool {
        match serde_json::to_string(event) {
            Ok(text) => self.0.send(Message::Text(text.into())).await.is_ok(),
            Err(e) => {
                warn!("cannot encode semantic event: {e}");
                true
            }
        }
    }
}

/// The events socket is server-to-client: client frames mean nothing, except
/// that the phone left.
fn phone_left(message: Option<Result<Message, axum::Error>>) -> bool {
    matches!(message, None | Some(Err(_)) | Some(Ok(Message::Close(_))))
}

async fn serve_events(socket: WebSocket, bus: Arc<EventBus>, cache: Arc<SessionCache>) {
    // Subscribe before sending the cursor: an event published in between
    // would be in neither the cursor nor the receiver.
    let (cursor, events) = bus.subscribe_with_cursor();
    relay_events(socket, cursor, events, |_| cache.revision()).await;
}

async fn serve_rex_events(socket: WebSocket, rex: crate::rex::RexBackend) {
    let (cursor, events) = rex.subscribe_with_cursor();
    relay_events(socket, cursor, events, |seq| seq).await;
}

/// Sends `stream.ready` at `cursor`, then every event after it. `revision`
/// gives the backend's snapshot revision for a stream event's seq.
async fn relay_events(socket: WebSocket, cursor: i64, mut events: broadcast::Receiver<SemanticEvent>, revision: impl Fn(i64) -> i64) {
    let (sink, mut phone) = socket.split();
    let mut sink = EventSink(sink);
    if !sink.send(&SemanticEvent::stream("stream.ready", cursor, revision(cursor))).await {
        return;
    }
    info!("events subscriber connected");
    let mut last_seq = cursor;
    loop {
        let event = tokio::select! {
            event = events.recv() => event,
            message = phone.next() => {
                if phone_left(message) {
                    break;
                }
                continue;
            }
        };
        let event = match event {
            Ok(event) => {
                last_seq = last_seq.max(event.seq);
                event
            }
            Err(broadcast::error::RecvError::Lagged(n)) => {
                // We dropped events this subscriber never saw: force a
                // refetch. Per-connection seq (last seen + 1), NOT the global
                // cursor: minting globally makes healthy subscribers see a
                // skip and refetch too — one slow phone storms everyone.
                warn!("events subscriber lagged {n}; forcing snapshot refetch");
                SemanticEvent::stream("snapshot.required", last_seq + 1, revision(last_seq + 1))
            }
            Err(broadcast::error::RecvError::Closed) => break,
        };
        if !sink.send(&event).await {
            break;
        }
    }
    info!("events subscriber disconnected");
}

async fn serve_core_events(socket: WebSocket, core: CoreClient, mut read_changed: broadcast::Receiver<()>) {
    let mut subscription = match core.subscribe().await {
        Ok(subscription) => subscription,
        Err(error) => {
            warn!("cannot subscribe to herdr-core events: {error:#}");
            return;
        }
    };
    let mut feed = CoreFeed {
        locations: herdrcore::locations(&subscription.initial.terminals),
        cursor: CoreEventCursor::new(subscription.initial.seq),
        core,
    };
    let (sink, mut phone) = socket.split();
    let mut sink = EventSink(sink);
    if !sink.send(&feed.stream_event("stream.ready")).await {
        return;
    }
    loop {
        let event = tokio::select! {
            notification = subscription.next() => match notification {
                Ok(Some(notification)) => match feed.translate(&notification).await {
                    Ok(event) => event,
                    Err(error) => {
                        // Staying open would leave the client showing a state
                        // with a known hole; close so it reconnects and
                        // bootstraps a fresh snapshot.
                        warn!("cannot resnapshot herdr-core after missed events: {error:#}; closing stream");
                        break;
                    }
                },
                Ok(None) => break,
                Err(error) => {
                    warn!("herdr-core event stream failed: {error:#}");
                    break;
                }
            },
            changed = read_changed.recv() => match changed {
                // snapshot.required is handled before the seq check by
                // SnapshotReducer, so reusing the cursor avoids minting a
                // sequence that collides with Core.
                Ok(()) | Err(broadcast::error::RecvError::Lagged(_)) => Some(feed.stream_event("snapshot.required")),
                Err(broadcast::error::RecvError::Closed) => break,
            },
            message = phone.next() => {
                if phone_left(message) {
                    break;
                }
                None
            }
        };
        if let Some(event) = event {
            if !sink.send(&event).await {
                break;
            }
        }
    }
}

/// One subscriber's view of Core's event stream.
struct CoreFeed {
    core: CoreClient,
    /// Terminal → (workspace, tab); Core events name only the terminal.
    locations: HashMap<String, (String, String)>,
    cursor: CoreEventCursor,
}

impl CoreFeed {
    fn stream_event(&self, kind: &str) -> SemanticEvent {
        SemanticEvent::stream(kind, self.cursor.seq(), self.cursor.seq())
    }

    /// The phone's event for a Core notification, if it has one. An error
    /// means the feed lost track of Core's state.
    async fn translate(&mut self, notification: &Value) -> Result<Option<SemanticEvent>> {
        match notification.get("method").and_then(Value::as_str).unwrap_or("") {
            "event" => {
                let kind = notification.pointer("/params/type").and_then(Value::as_str).unwrap_or("");
                if matches!(kind, "created" | "removed" | "finished" | "lost" | "restarted" | "labels") {
                    match self.core.snapshot().await {
                        Ok(snapshot) => self.locations = herdrcore::locations(&snapshot.terminals),
                        Err(error) => warn!("cannot refresh herdr-core locations: {error:#}"),
                    }
                }
                let event = herdrcore::translate_event(notification, &self.locations);
                Ok(event.filter(|event| self.cursor.observe(event.seq)))
            }
            "missed" => {
                let snapshot = self.core.snapshot().await?;
                self.locations = herdrcore::locations(&snapshot.terminals);
                self.cursor.resync(snapshot.seq);
                Ok(Some(self.stream_event("stream.ready")))
            }
            _ => Ok(None),
        }
    }
}


pub(super) async fn terminal_ws(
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
        let attach = crate::rex::terminal::Attach::from_query(&query);
        let rex = state.rex.clone();
        let block = pane_id.clone();
        return ws.on_upgrade(move |socket| async move {
            if let Err(error) = crate::rex::terminal::bridge(socket, rex, block.clone(), attach).await {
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
                *state.core_focus.lock_or_recover() = Some(focus);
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
