//! The phone side of an attached Herdr pane: one websocket watching a
//! [`TerminalSession`].

use super::*;

/// RAII guard: every run_bridge exit path (handshake failure, client close,
/// explicit release, frame-pump death) funnels through its Drop. The guard
/// decrements the bridge count exactly once, and only the last bridge wakes the
/// session for teardown — so a shared session survives one watcher going away,
/// and a dead handshake can never leave a ghost controller holding the resize
/// lock. Teardown goes through Notify, NOT the 64-deep command queue: a full
/// queue of coalesced resizes must never block the release.
struct BridgeGuard {
    session: Arc<TerminalSession>,
}
impl BridgeGuard {
    fn new(session: &Arc<TerminalSession>) -> Self {
        BridgeGuard { session: session.clone() }
    }
}
impl Drop for BridgeGuard {
    fn drop(&mut self) {
        // Never expect() in Drop: panicking during unwind aborts the process.
        // A poisoned mutex still yields its inner value — recover and proceed.
        let last = {
            let mut st = self
                .session
                .bridges
                .lock_or_recover();
            st.count = st.count.saturating_sub(1);
            if st.count == 0 {
                // Mark teardown before waking: a re-attach racing with the
                // pending shutdown must not reuse this dying session.
                st.closing = true;
                true
            } else {
                false
            }
        };
        if last {
            self.session.shutdown.notify_one();
        }
    }
}

pub(super) async fn run_bridge(
    session: Arc<TerminalSession>,
    socket: WebSocket,
    registry: Arc<TerminalRegistry>,
    pane_id: String,
    frames_rx: broadcast::Receiver<SessionFrame>,
    closed_rx: broadcast::Receiver<String>,
    rows: u32,
) -> Result<()> {
    let _guard = BridgeGuard::new(&session);
    run_bridge_inner(session, socket, registry, pane_id, frames_rx, closed_rx, rows).await
}

async fn run_bridge_inner(
    session: Arc<TerminalSession>,
    socket: WebSocket,
    registry: Arc<TerminalRegistry>,
    pane_id: String,
    mut frames_rx: broadcast::Receiver<SessionFrame>,
    mut closed_rx: broadcast::Receiver<String>,
    rows: u32,
) -> Result<()> {
    // Receivers arrive pre-subscribed from bridge(): any await between attach
    // and subscribe lets attach_failed slip through with zero receivers.
    // Pre-populate the view before the first frame with ONE coherent
    // pane.read recent capture: up to 1000 lines of real Herdr transcript
    // ending at the visible screen. The client feeds it verbatim, so history
    // and screen can never come from two different instants.
    let prelude = build_attach_prelude(&registry.herdr, &pane_id, rows).await;

    let (mut sink, mut stream) = socket.split();

    // Replay the latest known geometry first so the client never sizes blind.
    // history_* report the prelude outcome (audit P1: silent history loss).
    let ready = serde_json::json!({
        "type": "ready",
        "paneId": pane_id,
        "cols": 0,
        "rows": 0,
        "encoding": "ansi",
        "resumed": false,
        "historyRows": prelude.history_rows,
        "historyTruncated": prelude.history_truncated,
        "historyError": prelude.history_error,
        "visibleOk": prelude.visible_ok,
        "ping": true,
    });
    sink.send(Message::Text(ready.to_string().into()))
        .await
        .context("terminal socket broke before ready")?;
    if !prelude.bytes.is_empty()
        && sink.send(Message::Binary(prelude.bytes.into())).await.is_err() {
            return Ok(());
        }

    let input_tx = session.input_tx.clone();
    let (pong_tx, mut pong_rx) = mpsc::unbounded_channel::<String>();
    // Client → child traffic. Returns a close reason when the bridge should stop pulling
    // frames, or None when the socket itself ended.
    let pump_client = async {
        while let Some(msg) = stream.next().await {
            let msg = msg.context("terminal socket read failed")?;
            match msg {
                Message::Binary(bytes) => {
                    if input_tx.send(SessionCommand::Input(bytes.to_vec())).await.is_err() {
                        return Ok::<Option<String>, anyhow::Error>(Some("session ended".to_string()));
                    }
                }
                Message::Text(text) => {
                    if let Some(pong) = pong_for(&text) {
                        let _ = pong_tx.send(pong);
                        continue;
                    }
                    if !handle_client_text(&text, &input_tx, rows).await {
                        // Client asked for `release`: stop pulling; the single
                        // Release for this bridge goes out from the RAII guard at
                        // the bottom (only if we are the last bridge watching).
                        return Ok(None);
                    }
                }
                // Socket closed without an explicit release (app killed, network
                // drop, release frame lost in a race): same path as `release` —
                // stop pulling, let the guard decide about the session.
                Message::Close(_) => {
                    return Ok(None);
                }
                _ => {}
            }
        }
        Ok(None)
    };

    // Child → client traffic.
    let pump_frames = async {
        loop {
            tokio::select! {
                frame = frames_rx.recv() => {
                    match frame {
                        Ok(SessionFrame::Bytes(bytes)) => {
                            if sink.send(Message::Binary(bytes.into())).await.is_err() {
                                break;
                            }
                        }
                        Ok(SessionFrame::Ready { cols, rows, resumed }) => {
                            let ready = serde_json::json!({
                                "type": "ready", "paneId": pane_id,
                                "cols": cols, "rows": rows,
                                "encoding": "ansi", "resumed": resumed,
                                "ping": true,
                            });
                            if sink.send(Message::Text(ready.to_string().into())).await.is_err() {
                                break;
                            }
                        }
                        Err(broadcast::error::RecvError::Lagged(n)) => {
                            // Dropped PTY bytes desync the emulator with no recovery:
                            // send a resync marker so the client re-attaches clean
                            // instead of rendering corrupt frames forever.
                            warn!("terminal bridge for {pane_id} lagged {n} frames; forcing resync");
                            let resync = serde_json::json!({
                                "type": "closed", "reason": "lagged_resync",
                            });
                            let _ = sink.send(Message::Text(resync.to_string().into())).await;
                            break;
                        }
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
                Some(pong) = pong_rx.recv() => {
                    if sink.send(Message::Text(pong.into())).await.is_err() {
                        break;
                    }
                }
                closed = closed_rx.recv() => {
                    // Owned String arrives: no guard crosses the awaits below.
                    let reason = closed.unwrap_or_else(|_| "detached".to_string());
                    let _ = sink.send(Message::Text(
                        serde_json::json!({"type": "closed", "reason": reason}).to_string().into(),
                    )).await;
                    let _ = sink.close().await;
                    break;
                }
            }
        }
    };

    tokio::select! {
        result = pump_client => {
            match result {
                Ok(Some(reason)) => {
                    let _ = sink.send(Message::Text(
                        serde_json::json!({"type": "closed", "reason": reason}).to_string().into(),
                    )).await;
                }
                Ok(None) => {
                    // Client went away (socket closed or `release`): tell it the stream is
                    // over so it never hangs waiting for bytes that will never come.
                    let _ = sink.send(Message::Text(
                        serde_json::json!({"type": "closed", "reason": "detached"}).to_string().into(),
                    )).await;
                }
                Err(e) => debug!("terminal bridge client pump ended: {e:#}"),
            }
        }
        _ = pump_frames => {}
    }
    // The BridgeGuard (run_bridge) owns session teardown: when this returns, the
    // guard decrements exactly once and only the last bridge sends Release.
    let _ = sink.close().await;
    Ok(())
}


/// `{"type":"ping","id":N}` → `{"type":"pong","id":N}`, else `None`. The
/// phone pings only after input it sent went unanswered for a moment, so a
/// quiet pane costs no traffic; the pong proves the link still carries bytes.
pub fn pong_for(text: &str) -> Option<String> {
    if !text.contains("\"ping\"") {
        return None;
    }
    let value: serde_json::Value = serde_json::from_str(text).ok()?;
    (value.get("type")?.as_str()? == "ping")
        .then(|| serde_json::json!({"type": "pong", "id": value.get("id").cloned().unwrap_or(serde_json::Value::Null)}).to_string())
}

fn base64_decode(text: &str) -> anyhow::Result<Vec<u8>> {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD
        .decode(text)
        .map_err(|e| anyhow::anyhow!("bad base64: {e}"))
}

/// Reset used only by the visible-only fallback. The normal prelude is a
/// single `pane.read recent` capture and is fed verbatim.
const PRELUDE_CLEAR: &str = "\x1b[2J\x1b[H";

/// Outcome of the attach capture. `history_*` describe the transcript tail;
/// `visible_ok` says the prelude actually carries the live screen.
struct PreludeOutcome {
    bytes: Vec<u8>,
    history_rows: usize,
    history_truncated: bool,
    history_error: Option<String>,
    visible_ok: bool,
}

/// One pane.read(recent) is the whole prelude.
///
/// Herdr's `recent` source is a single coherent capture of scrollback PLUS the
/// visible screen (it ends at, and usually overlaps, the visible screen; less
/// and other alternate-screen apps return their screen as the tail). Feeding it
/// as one stream cannot splice two different points in time, needs no
/// content-based overlap guess, and keeps the real transcript in the engine's
/// local scrollback for panes without host scroll.
async fn build_attach_prelude(
    herdr: &crate::herdr::HerdrClient,
    pane_id: &str,
    rows: u32,
) -> PreludeOutcome {
    match herdr.pane_read_recent(pane_id, 1000).await {
        Ok(recent) if !recent.is_empty() => return prelude_from_recent(&recent, rows),
        Ok(_) => {}
        Err(e) => {
            let error = format!("{e:#}");
            tracing::warn!("attach transcript read failed for {pane_id} ({error}); trying visible");
            return prelude_from_visible(herdr, pane_id, Some(error)).await;
        }
    }

    // A genuinely blank screen (or a very young pane) can return an empty
    // transcript. Keep the visible-only fallback instead of attaching blank.
    prelude_from_visible(herdr, pane_id, None).await
}

async fn prelude_from_visible(
    herdr: &crate::herdr::HerdrClient,
    pane_id: &str,
    recent_error: Option<String>,
) -> PreludeOutcome {
    match herdr.pane_read_visible(pane_id).await {
        Ok(visible) => visible_prelude(&visible, recent_error),
        Err(e) => {
            tracing::warn!("attach visible read failed for {pane_id} ({e:#})");
            let error = match recent_error {
                Some(recent) => format!("recent fetch failed: {recent}; visible fetch failed: {e:#}"),
                None => format!("visible fetch failed: {e:#}"),
            };
            PreludeOutcome {
                bytes: vec![],
                history_rows: 0,
                history_truncated: false,
                history_error: Some(error),
                visible_ok: false,
            }
        }
    }
}

/// Fallback for a blank/failed transcript: paint only the live screen. This is
/// still one capture, never a splice of two reads.
fn visible_prelude(visible: &str, recent_error: Option<String>) -> PreludeOutcome {
    PreludeOutcome {
        bytes: format!("{PRELUDE_CLEAR}{visible}").into_bytes(),
        history_rows: 0,
        history_truncated: false,
        history_error: recent_error.map(|e| format!("recent fetch failed: {e}")),
        visible_ok: true,
    }
}

/// Pure part of the single-capture prelude: the transcript bytes are sent
/// verbatim. `rows` only estimates how many rows will scroll off the client's
/// viewport for diagnostics.
fn prelude_from_recent(recent: &str, rows: u32) -> PreludeOutcome {
    let lines = recent.lines().count();
    PreludeOutcome {
        bytes: recent.as_bytes().to_vec(),
        history_rows: lines.saturating_sub(rows.max(1) as usize),
        // Herdr caps `recent` at ~1000 lines; a full read may have been clipped.
        history_truncated: lines >= 1000,
        history_error: None,
        visible_ok: true,
    }
}

/// Returns false when the bridge should stop (client sent `release`).
async fn handle_client_text(
    text: &str,
    input_tx: &mpsc::Sender<SessionCommand>,
    viewport_rows: u32,
) -> bool {
    let value: serde_json::Value = match serde_json::from_str(text) {
        Ok(value) => value,
        Err(_) => return true, // malformed JSON is ignored, not fatal
    };
    let kind = value.get("type").and_then(|t| t.as_str()).unwrap_or("");
    let send = async |cmd: SessionCommand| input_tx.send(cmd).await.is_ok();
    match kind {
        "input.text" => {
            let text = value.get("text").and_then(|t| t.as_str()).unwrap_or("");
            if text.is_empty() {
                return true;
            }
            send(SessionCommand::Text(text.to_string())).await;
            true
        }
        "input.bytes" => {
            let encoded = value.get("bytes").and_then(|b| b.as_str()).unwrap_or("");
            let bytes = match base64_decode(encoded) {
                Ok(bytes) => bytes,
                Err(_) => return true, // malformed payload is ignored, not fatal
            };
            send(SessionCommand::Input(bytes)).await;
            true
        }
        "resize" => {
            let cols = value.get("cols").and_then(|c| c.as_u64()).unwrap_or(0) as u32;
            let rows = value.get("rows").and_then(|r| r.as_u64()).unwrap_or(0) as u32;
            if cols == 0 || rows == 0 {
                return true;
            }
            send(SessionCommand::Resize(cols, rows)).await;
            true
        }
        "scroll" => {
            let direction = value.get("direction").and_then(|d| d.as_str()).unwrap_or("down");
            let lines = (value.get("lines").and_then(|l| l.as_u64()).unwrap_or(5) as u32).max(1);
            // `unit` tells us what `lines` counts. The view only has whole
            // screens when the host has no scrollback, so it sends pages; the
            // rest of the pipeline works in rows, and one page is one viewport.
            let pages = value.get("unit").and_then(|u| u.as_str()) == Some("pages");
            let rows = if pages {
                lines.saturating_mul(viewport_rows.max(1))
            } else {
                lines
            };
            let up = direction != "down";
            let action = scroll_policy::scroll_action(ScrollRequest {
                backend: ScrollBackend::Herdr,
                app_identity: None,
                alt_screen: false,
                mouse_tracking: false,
                // Kept for the shared contract; the Herdr transport routes
                // page keys itself and never types into a shell.
                allow_page_key: value
                    .get("allowPageKey")
                    .and_then(|a| a.as_bool())
                    .unwrap_or(false),
                lines: if up { -(rows as i64) } else { rows as i64 },
            });
            if action != ScrollAction::Ignore {
                send(SessionCommand::Scroll(action)).await;
            }
            true
        }
        "host_scroll" => {
            let offset = value.get("offsetFromBottom").and_then(|o| o.as_u64()).unwrap_or(0);
            send(SessionCommand::HostScroll(offset)).await;
            true
        }
        "mouse" => {
            let action = value.get("action").and_then(|a| a.as_str()).unwrap_or("down").to_string();
            let button = value.get("button").and_then(|b| b.as_str()).unwrap_or("left").to_string();
            let column = value.get("column").and_then(|c| c.as_u64()).unwrap_or(0) as u32;
            let row = value.get("row").and_then(|r| r.as_u64()).unwrap_or(0) as u32;
            send(SessionCommand::Mouse(action, button, column, row)).await;
            true
        }
        "release" => false,
        _ => true, // unknown frames from a newer client: ignore
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::FutureExt;

    #[test]
    fn recent_capture_is_sent_verbatim() {
        // One capture: ANSI and CRLF stay byte-identical; no CLEAR and no
        // separate visible block that could come from another instant.
        let recent = "\x1b[32mh1\x1b[0m\r\nh2\nv1\nv2\n$ ";
        let prelude = prelude_from_recent(recent, 3);
        assert_eq!(prelude.bytes, recent.as_bytes());
        assert!(!prelude.bytes.starts_with(PRELUDE_CLEAR.as_bytes()));
        assert_eq!(prelude.history_rows, 2); // 5 lines - 3 viewport rows
        assert!(!prelude.history_truncated);
        assert!(prelude.visible_ok);
        assert_eq!(prelude.history_error, None);
    }

    #[test]
    fn recent_capture_reports_the_read_cap() {
        let recent = (1..=1000)
            .map(|n| format!("line-{n}"))
            .collect::<Vec<_>>()
            .join("\n");
        let prelude = prelude_from_recent(&recent, 40);
        assert!(prelude.history_truncated);
        assert_eq!(prelude.history_rows, 960);
    }

    #[test]
    fn visible_fallback_is_one_capture_after_a_clear() {
        let prelude = visible_prelude("v1\n$ ", Some("recent timeout".to_string()));
        assert!(prelude.bytes.starts_with(PRELUDE_CLEAR.as_bytes()));
        assert!(prelude.bytes.ends_with(b"v1\n$ "));
        assert_eq!(prelude.history_rows, 0);
        assert!(prelude.visible_ok);
        assert_eq!(
            prelude.history_error.as_deref(),
            Some("recent fetch failed: recent timeout")
        );
    }

    #[tokio::test]
    async fn client_control_contract() {
        let (tx, mut rx) = mpsc::channel(8);
        assert!(handle_client_text(r#"{"type":"input.text","text":"echo hi\r"}"#, &tx, 24).await);
        assert!(handle_client_text(r#"{"type":"input.text","text":""}"#, &tx, 24).await);
        assert!(handle_client_text(r#"{"type":"input.bytes","bytes":"AQI="}"#, &tx, 24).await);
        assert!(handle_client_text(r#"{"type":"input.bytes","bytes":"!!!"}"#, &tx, 24).await);
        assert!(handle_client_text(r#"{"type":"resize","cols":100,"rows":30}"#, &tx, 24).await);
        assert!(handle_client_text(r#"{"type":"scroll","direction":"up","lines":5}"#, &tx, 24).await);
        assert!(handle_client_text(
            r#"{"type":"mouse","action":"down","button":"left","column":3,"row":4}"#,
            &tx,
            24,
        )
        .await);
        // unit=pages is converted to rows before the action leaves the parser.
        assert!(handle_client_text(
            r#"{"type":"scroll","direction":"up","lines":2,"unit":"pages"}"#,
            &tx,
            24
        )
        .await);
        assert!(handle_client_text("not json at all", &tx, 24).await);
        assert!(handle_client_text(r#"{"type":"something-new","x":1}"#, &tx, 24).await);
        assert!(!handle_client_text(r#"{"type":"release"}"#, &tx, 24).await);
        assert!(handle_client_text(r#"{"type":"resize","cols":0,"rows":0}"#, &tx, 24).await);

        let mut got = vec![];
        while let Ok(cmd) = rx.try_recv() {
            got.push(cmd);
        }
        assert_eq!(got.len(), 6);
        assert!(matches!(&got[0], SessionCommand::Text(t) if t == "echo hi\r"));
        assert!(matches!(&got[1], SessionCommand::Input(b) if b == &[1, 2]));
        assert!(matches!(got[2], SessionCommand::Resize(100, 30)));
        assert!(matches!(
            &got[3],
            SessionCommand::Scroll(a) if *a == ScrollAction::PageKey { up: true, rows: 5 }
        ));
        assert!(matches!(&got[4], SessionCommand::Mouse(a, b, 3, 4) if a == "down" && b == "left"));
        assert!(matches!(
            &got[5],
            SessionCommand::Scroll(a) if *a == ScrollAction::PageKey { up: true, rows: 48 }
        ));
    }

    #[test]
    fn a_ping_gets_its_pong_and_nothing_else_does() {
        assert_eq!(pong_for(r#"{"type":"ping","id":7}"#).as_deref(), Some(r#"{"id":7,"type":"pong"}"#));
        assert_eq!(pong_for(r#"{"type":"resize","cols":80,"rows":24}"#), None);
        assert_eq!(pong_for(r#"{"type":"input.text","text":"\"ping\""}"#), None);
    }

    /// The production BridgeGuard owns exactly-once teardown: dropping it
    /// decrements once, and only the last bridge over a session wakes run_session
    /// and marks it closing. This test exercises the REAL guard, not a copy —
    /// if the production Drop breaks, this goes red.
    #[test]
    fn bridge_guard_last_only_releases() {
        let session = test_session(2);

        // First bridge leaving: count drops to 1, no shutdown notification,
        // session still reusable.
        // NOTE: the count assert must run AFTER the guard drops (outside the
        // block) — inside, the guard is still alive and the count is still 2.
        {
            let _g = BridgeGuard::new(&session);
        }
        {
            let st = session.bridges.lock().expect("poisoned");
            assert_eq!(st.count, 1);
            assert!(!st.closing, "open session must stay reusable");
        }
        assert!(
            session.shutdown.notified().now_or_never().is_none(),
            "first bridge must not wake the session"
        );

        // Last bridge leaving: count hits 0, closing flips, shutdown fires once.
        {
            let _g = BridgeGuard::new(&session);
        }
        {
            let st = session.bridges.lock().expect("poisoned");
            assert_eq!(st.count, 0);
            assert!(st.closing, "drained session must refuse reuse");
        }
        assert!(
            session.shutdown.notified().now_or_never().is_some(),
            "last bridge must wake the session exactly once"
        );
        // Notify is a oneshot permit: a second wait finds nothing new.
        assert!(
            session.shutdown.notified().now_or_never().is_none(),
            "no duplicate wakeup"
        );
    }

    /// Test-only session with `n` bridges watching. Production attach() builds
    /// the real ones; this mirrors its fields without spawning run_session.
    fn test_session(n: usize) -> Arc<TerminalSession> {
        let (input_tx, _input_rx) = mpsc::channel::<SessionCommand>(8);
        let (frames_tx, _) = broadcast::channel::<SessionFrame>(8);
        let (closed_tx, _) = broadcast::channel::<String>(2);
        let (restore_tx, _restore_rx) = mpsc::channel::<RestoreViewport>(2);
        Arc::new(TerminalSession {
            pane_id: "w1:pX".to_string(),
            input_tx,
            frames_tx,
            closed_tx,
            last_close_reason: std::sync::Mutex::new(None),
            restore_tx,
            bridges: std::sync::Mutex::new(BridgeState { count: n, closing: false }),
            shutdown: tokio::sync::Notify::new(),
        })
    }
}
