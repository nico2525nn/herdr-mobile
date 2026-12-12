//! `/v1/terminal/{block}` for the Rex backend.
//!
//! The daemon terminates Rex's data stream and keeps a libghostty mirror of
//! the block. The phone gets a *trimmed* snapshot cut from the mirror, then
//! the live bytes from exactly that cut. Mirror updates and the decision to
//! forward a piece happen under one lock, so a re-cut (phone fell behind, or
//! asked for more history) is always consistent: pieces before the cut are
//! inside the snapshot, pieces after it are sent after it.
//!
//! The mirror is always fed, whatever the phone does: Rex pauses a
//! terminal's output for a client that stops reading, and a backgrounded
//! phone must never stall the program for every other device.
//!
//! Phone protocol (additions to the Herdr one):
//! - server → `{"type":"size",...}`, then `{"type":"snapshot","bytes":N,
//!   "historyRows":H}` and one binary frame of N bytes (a Ghostty snapshot),
//!   then live VT as binary frames;
//! - server → `{"type":"size","cols","rows","owner"}`: the block's real grid
//!   (the owner's size; `owner` is true when this phone owns it);
//! - client → `{"type":"history","rows":N}`: re-cut with N history rows.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use axum::extract::ws::{Message, WebSocket};
use base64::Engine;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::sync::{mpsc, Notify};
use tracing::{debug, info, warn};

use super::conn::{RexConn, RexEvent};
use super::data::{ApcSplitter, DataStream, Piece};
use super::RexBackend;
use crate::ghostty::{GhosttyError, Terminal};

/// Default history rows in the first snapshot: enough to scroll back a few
/// screens locally, small enough for a phone link (~15-40 KB typical).
pub const DEFAULT_HISTORY_ROWS: usize = 1_000;
/// Pieces queued for the phone before the bridge stops queueing and re-cuts.
const PHONE_QUEUE: usize = 512;
/// Kitty image storage of the mirror, per screen (primary and alternate), so
/// of every snapshot cut for a phone. The newest images that fit are kept.
/// An agent that draws images left 18.4 MB of them in a pane whose text was
/// 54 KB, and every attach sent all of it; 2 MiB per screen still cut 4.7 MB.
pub const PHONE_IMAGE_BUDGET: u64 = 1 << 20;
/// The largest attach snapshot we accept from Rex (its own cap is 64 MiB).
const MAX_SNAPSHOT: usize = 80 << 20;

enum Out {
    Bytes(Vec<u8>),
    Text(String),
}

struct Shared {
    mirror: Terminal,
    splitter: ApcSplitter,
    /// `Some(rows)`: stop forwarding; the writer re-cuts with `rows` history.
    resync: Option<usize>,
    /// History rows the phone last asked for; a backpressure re-cut keeps
    /// them so a slow link never takes back history the phone already has.
    granted: usize,
    size: (u32, u32),
    /// Rex sends the real grid in a `resize` right after the snapshot; the
    /// first cut waits for it so the phone never sizes for a guess.
    size_known: bool,
    owner: Option<String>,
}

pub async fn bridge(
    socket: WebSocket,
    backend: RexBackend,
    block_id: String,
    cols: u32,
    rows: u32,
    history: usize,
    snapshot_ok: bool,
) -> Result<()> {
    let (mut sink, mut source) = socket.split();
    let fail = |code: &str, message: String| json!({"type": "error", "code": code, "message": message}).to_string();
    if !crate::ghostty::AVAILABLE {
        let _ = sink.send(Message::Text(fail("unavailable", "this daemon build has no libghostty-vt".into()).into())).await;
        return Ok(());
    }
    if !snapshot_ok {
        let _ = sink
            .send(Message::Text(fail("app_update_required", "Rex panes need a Herdr Mobile build that reads snapshots".into()).into()))
            .await;
        return Ok(());
    }

    // Phone messages, read from the start: a phone that leaves while the
    // snapshot is still loading (a quick tab switch) must stop the bridge,
    // or every abandoned pane keeps decoding megabytes and starves the one
    // the user landed on.
    let phone_gone = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (phone_tx, mut phone_rx) = mpsc::unbounded_channel::<Message>();
    let phone_reader = {
        let phone_gone = phone_gone.clone();
        tokio::spawn(async move {
            while let Some(message) = source.next().await {
                match message {
                    Ok(Message::Close(_)) | Err(_) => break,
                    Ok(message) => {
                        if phone_tx.send(message).is_err() {
                            break;
                        }
                    }
                }
            }
            phone_gone.store(true, std::sync::atomic::Ordering::SeqCst);
        })
    };
    let left = || phone_gone.load(std::sync::atomic::Ordering::SeqCst);

    // A control connection of its own: this phone is one Rex client, so
    // ownership follows it and ends with it.
    let hub = backend.conn().await?;
    let session_id = match backend.session_of_block(&hub, &block_id).await {
        Ok(session) => session,
        Err(error) => {
            let _ = sink.send(Message::Text(fail("pane_not_found", format!("{error:#}")).into())).await;
            return Err(error);
        }
    };
    let (events_tx, _events_rx) = mpsc::unbounded_channel::<RexEvent>();
    let conn = RexConn::connect(backend.socket(), "phone", events_tx).await?;
    let my_client = conn.welcome.client_id.clone();
    conn.call("session.attach", json!({"session_id": session_id})).await?;
    let ticket = conn
        .call(
            "data.connect",
            json!({"session_id": session_id, "block_id": block_id, "data_ref_id": "terminal", "subprotocol": super::data::SUBPROTOCOL}),
        )
        .await?;
    let ticket = ticket.get("ticket").and_then(Value::as_str).ok_or_else(|| anyhow!("rex data.connect returned no ticket"))?.to_owned();
    // Viewing asks for the size; it only applies when nobody owns the block.
    // No resize from the query: a fresh screen attaches before it has
    // measured (90x30), and agents redraw their whole transcript on every
    // resize. The phone sends its measured grid as soon as it has one.
    let _ = conn
        .call("session.own_block", json!({"session_id": session_id, "block_ids": [block_id], "mode": "request"}))
        .await;

    info!(%block_id, cols, rows, history, client = ?my_client, "rex terminal bridge started");
    let mut data = DataStream::open(backend.socket(), &ticket).await?;
    let nonce = data.welcome.nonce;

    // Read until the attach snapshot decodes; what follows is live VT.
    let mut buffer: Vec<u8> = Vec::new();
    let mut tried_at = 0usize;
    let started = tokio::time::Instant::now();
    let decoded = loop {
        if left() {
            data.close().await;
            let _ = conn.call("session.disown_block", json!({"session_id": session_id, "block_ids": [block_id]})).await;
            debug!("phone left before the rex snapshot loaded");
            return Ok(());
        }
        // A big snapshot arrives in many frames: retry after it doubles, or
        // when the stream pauses (the last frames of a snapshot followed by
        // a quiet terminal). Each failed try decodes everything so far, so
        // doubling keeps the total under twice one decode.
        let grew = match tokio::time::timeout(Duration::from_millis(50), data.next()).await {
            Ok(next) => {
                let chunk = next?.ok_or_else(|| anyhow!("rex data stream ended before its snapshot"))?;
                buffer.extend_from_slice(&chunk);
                if buffer.len() > MAX_SNAPSHOT {
                    return Err(anyhow!("rex snapshot exceeds {MAX_SNAPSHOT} bytes"));
                }
                buffer.len() >= tried_at * 2
            }
            Err(_) => {
                if started.elapsed() > Duration::from_secs(20) {
                    return Err(anyhow!("rex snapshot timed out"));
                }
                buffer.len() > tried_at
            }
        };
        if !grew || buffer.is_empty() {
            continue;
        }
        tried_at = buffer.len();
        // Off the runtime threads: an 18 MB snapshot takes a while.
        let attempt = std::mem::take(&mut buffer);
        let (attempt, result) = tokio::task::spawn_blocking(move || {
            let result = Terminal::decode_with(&attempt, Some(PHONE_IMAGE_BUDGET));
            (attempt, result)
        })
        .await
        .context("snapshot decode task")?;
        buffer = attempt;
        match result {
            Ok(decoded) => break decoded,
            Err(GhosttyError::Incomplete) => continue,
            Err(error) => return Err(error.into()),
        }
    };
    let history_total = decoded.history_rows;
    let shared = Arc::new(Mutex::new(Shared {
        mirror: decoded.terminal,
        splitter: ApcSplitter::new(nonce),
        resync: Some(history),
        granted: history,
        size: (cols, rows),
        size_known: false,
        owner: None,
    }));
    let tail = buffer.split_off(decoded.consumed);
    drop(buffer);
    {
        let mut guard = shared.lock().unwrap();
        let pieces = guard.splitter.feed(&tail);
        apply(&mut guard, pieces, None);
    }

    let ready = json!({
        "type": "ready",
        "paneId": block_id,
        "cols": cols,
        "rows": rows,
        "encoding": "snapshot",
        "backend": "rex",
        "resumed": false,
        // What the mirror holds. The rows actually sent are in each snapshot
        // header: the cut is page-granular and keeps at least what was asked.
        "historyRows": history_total,
        "historyTruncated": false,
        "historyError": null,
        "visibleOk": true,
    });
    sink.send(Message::Text(ready.to_string().into())).await.context("phone closed before ready")?;

    let (out_tx, mut out_rx) = mpsc::channel::<Out>(PHONE_QUEUE);
    let wake = Arc::new(Notify::new());

    // Rex → mirror (+ phone). Never blocks on the phone.
    let reader = {
        let shared = shared.clone();
        let wake = wake.clone();
        let out_tx = out_tx.clone();
        let my_client = my_client.clone();
        tokio::spawn(async move {
            let result: Result<()> = async {
                while let Some(chunk) = data.next().await? {
                    // Scoped: the guard must not live across an await.
                    let (exited, needs_wake) = {
                        let mut guard = shared.lock().unwrap();
                        let pieces = guard.splitter.feed(&chunk);
                        let exited = apply(&mut guard, pieces, Some((&out_tx, my_client.as_deref())));
                        (exited, guard.resync.is_some() || guard.size_known)
                    };
                    if needs_wake {
                        wake.notify_one();
                    }
                    if exited {
                        let _ = out_tx.send(Out::Text(json!({"type": "closed", "reason": "finished"}).to_string())).await;
                        break;
                    }
                }
                Ok(())
            }
            .await;
            data.close().await;
            if let Err(error) = &result {
                debug!("rex data stream ended: {error:#}");
            }
            let _ = out_tx.send(Out::Text(json!({"type": "closed", "reason": "closed"}).to_string())).await;
        })
    };
    drop(out_tx);

    // Phone writer: re-cuts on demand, otherwise forwards in order.
    let writer = {
        let shared = shared.clone();
        let wake = wake.clone();
        let my_client = my_client.clone();
        tokio::spawn(async move {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
            while !shared.lock().unwrap().size_known && tokio::time::Instant::now() < deadline {
                let _ = tokio::time::timeout_at(deadline, wake.notified()).await;
            }
            loop {
                let pending = shared.lock().unwrap().resync;
                if let Some(rows) = pending {
                    // Everything queued is already inside the mirror, except
                    // the stream's end: a `closed` dropped here left the phone
                    // waiting on a pane whose program had exited.
                    let mut closing: Option<String> = None;
                    while let Ok(out) = out_rx.try_recv() {
                        if let Out::Text(text) = out {
                            if text.contains("\"closed\"") {
                                closing = Some(text);
                            }
                        }
                    }
                    let started = std::time::Instant::now();
                    let cut = {
                        let mut guard = shared.lock().unwrap();
                        let snapshot = guard.mirror.encode_trimmed(rows);
                        guard.resync = None;
                        (snapshot, guard.size, guard.owner.clone())
                    };
                    let (snapshot, (cols, rows_now), owner) = cut;
                    let (snapshot, kept) = match snapshot {
                        Ok(snapshot) => snapshot,
                        Err(error) => {
                            warn!("rex snapshot cut failed: {error}");
                            break;
                        }
                    };
                    // Size first: the phone sizes its engine and buffers for
                    // the grid before the snapshot that has that grid lands.
                    let size = size_frame(cols, rows_now, owner.as_deref(), my_client.as_deref());
                    info!(bytes = snapshot.len(), kept, requested = rows, ms = started.elapsed().as_millis() as u64, "rex snapshot cut");
                    let header = json!({"type": "snapshot", "bytes": snapshot.len(), "historyRows": kept, "requestedRows": rows});
                    if sink.send(Message::Text(size.into())).await.is_err()
                        || sink.send(Message::Text(header.to_string().into())).await.is_err()
                        || sink.send(Message::Binary(snapshot.into())).await.is_err()
                    {
                        break;
                    }
                    if let Some(text) = closing {
                        let _ = sink.send(Message::Text(text.into())).await;
                        break;
                    }
                    continue;
                }
                tokio::select! {
                    out = out_rx.recv() => {
                        let Some(out) = out else { break };
                        let message = match out {
                            Out::Bytes(bytes) => Message::Binary(bytes.into()),
                            Out::Text(text) => Message::Text(text.into()),
                        };
                        let closing = matches!(&message, Message::Text(t) if t.as_str().contains("\"closed\""));
                        if sink.send(message).await.is_err() || closing {
                            break;
                        }
                    }
                    _ = wake.notified() => {}
                }
            }
            let _ = sink.close().await;
        })
    };

    // Phone → Rex.
    let mut owned = false;
    while let Some(message) = phone_rx.recv().await {
        let text = match message {
            Message::Text(text) => text,
            Message::Binary(bytes) => {
                take_once(&conn, &session_id, &block_id, &mut owned).await;
                write(&conn, &session_id, &block_id, &bytes).await?;
                continue;
            }
            _ => continue,
        };
        let Ok(value) = serde_json::from_str::<Value>(text.as_str()) else { continue };
        match value.get("type").and_then(Value::as_str).unwrap_or("") {
            "input.text" => {
                take_once(&conn, &session_id, &block_id, &mut owned).await;
                let text = value.get("text").and_then(Value::as_str).unwrap_or("");
                write(&conn, &session_id, &block_id, text.as_bytes()).await?;
            }
            "input.bytes" => {
                take_once(&conn, &session_id, &block_id, &mut owned).await;
                let encoded = value.get("bytes").and_then(Value::as_str).unwrap_or("");
                let bytes = base64::engine::general_purpose::STANDARD.decode(encoded).context("invalid input.bytes base64")?;
                write(&conn, &session_id, &block_id, &bytes).await?;
            }
            "resize" => {
                let cols = value.get("cols").and_then(Value::as_u64).unwrap_or(0);
                let rows = value.get("rows").and_then(Value::as_u64).unwrap_or(0);
                if cols > 0 && rows > 0 {
                    let _ = conn
                        .block_call("com.superlogical.terminal.resize", &session_id, &block_id, json!({"columns": cols, "rows": rows}))
                        .await;
                }
            }
            "mouse" => {
                take_once(&conn, &session_id, &block_id, &mut owned).await;
                if let Some(bytes) = sgr_mouse(&value) {
                    write(&conn, &session_id, &block_id, bytes.as_bytes()).await?;
                }
            }
            "history" => {
                let rows = value.get("rows").and_then(Value::as_u64).unwrap_or(DEFAULT_HISTORY_ROWS as u64) as usize;
                {
                    let mut guard = shared.lock().unwrap();
                    guard.granted = rows.max(1);
                    guard.resync = Some(guard.resync.unwrap_or(0).max(guard.granted));
                }
                wake.notify_one();
            }
            "release" => break,
            // Scrolling is local on Rex panes; wheel reaches programs as
            // mouse input the engine encodes itself.
            "scroll" | "host_scroll" => {}
            other => debug!("ignoring rex terminal control {other:?}"),
        }
    }
    let _ = conn.call("session.disown_block", json!({"session_id": session_id, "block_ids": [block_id]})).await;
    reader.abort();
    writer.abort();
    phone_reader.abort();
    info!("rex terminal bridge for {block_id} ended");
    Ok(())
}

/// Applies pieces to the mirror and, unless a re-cut is pending, queues them
/// for the phone. Returns true when the program exited.
fn apply(shared: &mut Shared, pieces: Vec<Piece>, phone: Option<(&mpsc::Sender<Out>, Option<&str>)>) -> bool {
    let mut exited = false;
    for piece in pieces {
        let out = match piece {
            Piece::Output(bytes) => {
                shared.mirror.write(&bytes);
                Out::Bytes(bytes)
            }
            Piece::Message(message) => match message.get("type").and_then(Value::as_str).unwrap_or("") {
                "resize" => {
                    debug!(%message, "rex resize");
                    let cols = message.get("cols").and_then(Value::as_u64).unwrap_or(0) as u32;
                    let rows = message.get("rows").and_then(Value::as_u64).unwrap_or(0) as u32;
                    let cw = message.get("cell_width_px").and_then(Value::as_u64).unwrap_or(0) as u32;
                    let ch = message.get("cell_height_px").and_then(Value::as_u64).unwrap_or(0) as u32;
                    let _ = shared.mirror.resize(cols as u16, rows as u16, cw, ch);
                    shared.size = (cols, rows);
                    shared.size_known = true;
                    shared.owner = message.get("owner").and_then(Value::as_str).map(str::to_owned);
                    let mine = phone.and_then(|(_, me)| me);
                    Out::Text(size_frame(cols, rows, shared.owner.as_deref(), mine))
                }
                "child_exited" => {
                    exited = true;
                    continue;
                }
                // theme: the phone keeps its own palette.
                _ => continue,
            },
        };
        if shared.resync.is_some() {
            continue;
        }
        if let Some((tx, _)) = phone {
            if tx.try_send(out).is_err() {
                // The phone is behind: stop queueing and re-cut from the
                // mirror once the writer has drained.
                shared.resync = Some(shared.granted);
            }
        }
    }
    exited
}

fn size_frame(cols: u32, rows: u32, owner: Option<&str>, me: Option<&str>) -> String {
    json!({"type": "size", "cols": cols, "rows": rows, "owner": owner.is_some() && owner == me}).to_string()
}

async fn take_once(conn: &RexConn, session_id: &str, block_id: &str, owned: &mut bool) {
    if *owned {
        return;
    }
    *owned = true;
    // Interacting makes this phone the owner, as Rex's own clients do; the
    // desktop gets its size back when the phone disowns or disconnects.
    if let Err(error) = conn
        .call("session.own_block", json!({"session_id": session_id, "block_ids": [block_id], "mode": "take"}))
        .await
    {
        debug!("rex own_block take failed: {error:#}");
    }
}

async fn write(conn: &RexConn, session_id: &str, block_id: &str, bytes: &[u8]) -> Result<()> {
    if bytes.is_empty() {
        return Ok(());
    }
    // `write` takes a string; key encodings are ASCII and typed text is
    // UTF-8. Awaiting each write keeps input in order (write is unordered).
    let data = String::from_utf8_lossy(bytes);
    conn.block_call("com.superlogical.terminal.write", session_id, block_id, json!({"data": data})).await?;
    Ok(())
}

fn sgr_mouse(value: &Value) -> Option<String> {
    let action = value.get("action").and_then(Value::as_str).unwrap_or("down");
    let button = match value.get("button").and_then(Value::as_str).unwrap_or("left") {
        "left" => 0,
        "middle" => 1,
        "right" => 2,
        _ => return None,
    };
    let column = value.get("column").and_then(Value::as_u64).unwrap_or(0).saturating_add(1);
    let row = value.get("row").and_then(Value::as_u64).unwrap_or(0).saturating_add(1);
    let suffix = if action == "up" { 'm' } else { 'M' };
    Some(format!("\u{1b}[<{button};{column};{row}{suffix}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn size_frame_marks_ownership() {
        let mine: Value = serde_json::from_str(&size_frame(80, 24, Some("client:a"), Some("client:a"))).unwrap();
        assert_eq!(mine["owner"], true);
        let theirs: Value = serde_json::from_str(&size_frame(80, 24, Some("client:b"), Some("client:a"))).unwrap();
        assert_eq!(theirs["owner"], false);
        let nobody: Value = serde_json::from_str(&size_frame(80, 24, None, Some("client:a"))).unwrap();
        assert_eq!(nobody["owner"], false);
    }

    #[cfg(has_ghostty)]
    #[test]
    fn a_full_phone_queue_switches_to_a_recut() {
        let bytes = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/rex-seed/seq5000.data.bin")).unwrap();
        let decoded = Terminal::decode(&bytes).unwrap();
        let mut shared = Shared { mirror: decoded.terminal, splitter: ApcSplitter::new(1), resync: None, granted: 8_000, size: (80, 24), size_known: true, owner: None };
        let (tx, _rx) = mpsc::channel::<Out>(1);
        let pieces = vec![Piece::Output(b"a".to_vec()), Piece::Output(b"b".to_vec())];
        apply(&mut shared, pieces, Some((&tx, None)));
        assert_eq!(shared.resync, Some(8_000), "the second piece found the queue full; the re-cut keeps granted history");
    }
}
