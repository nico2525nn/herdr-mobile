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
//! - with `compress=zstd` in the query, `ready` says `"compression":"zstd"`
//!   and every binary frame after it (snapshots and live VT) is one flushed
//!   chunk of a single zstd stream per connection. Context carries across
//!   frames: a TUI redraw costs a few bytes once its screen has been sent.
//!   A one-byte binary frame is raw (a compressed chunk never is one byte).
//! - with `images=webp` too, images visible in a snapshot travel beside it:
//!   the snapshot keeps their placements with zeroed pixels, then
//!   `{"type":"images","items":[{"id","hash","width","height"}]}` lists them.
//!   The phone fills cached ones itself and asks for the rest with
//!   `{"type":"images_want","hashes":[...]}`; each comes back as
//!   `{"type":"image","hash","id","width","height","bytes":N}` and one WebP
//!   frame. The phone restores pixels with a Kitty root-frame edit.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use axum::extract::ws::{Message, WebSocket};
use base64::Engine;
use futures_util::stream::SplitStream;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::sync::{mpsc, Notify};
use tokio::task::JoinHandle;
use tracing::{debug, info, warn};

use super::conn::{RexConn, RexEvent};
use super::data::{ApcSplitter, DataStream};
use super::mirror::{apply, Shared};
use super::phone::{Compressor, Out, PhoneWriter, Request};
use super::RexBackend;
use crate::ghostty::{Decoded, GhosttyError, Terminal};
use crate::sync::MutexExt;

/// Default history rows in the first snapshot: a few screens of local
/// scroll; scrolling past them asks for more (the app's history ladder).
pub const DEFAULT_HISTORY_ROWS: usize = 150;
/// Pieces queued for the phone before the bridge stops queueing and re-cuts.
const PHONE_QUEUE: usize = 512;
/// Kitty image storage of the mirror, per screen: Rex's own cap, so the
/// mirror drops nothing a snapshot to the phone might need. Restoring under
/// a smaller budget keeps the newest images, placed or not (measured), and
/// lost images still on screen.
pub const MIRROR_IMAGE_LIMIT: u64 = 64 << 20;
/// The largest attach snapshot we accept from Rex (its own cap is 64 MiB).
const MAX_SNAPSHOT: usize = 80 << 20;

/// Most images one `images_want` may ask for.
pub(super) const MAX_WANTED: usize = 64;

/// What the phone asked for in the attach query.
#[derive(Debug, Clone, PartialEq)]
pub struct Attach {
    pub cols: u32,
    pub rows: u32,
    /// History rows in the first snapshot.
    pub history: usize,
    /// The phone reads Ghostty snapshots (`prelude=snapshot`).
    pub snapshot_ok: bool,
    /// `compress=zstd`.
    pub compress: bool,
    /// `images=webp`: visible images travel beside the snapshot.
    pub side_images: bool,
}

impl Attach {
    pub fn from_query(query: &std::collections::HashMap<String, String>) -> Self {
        let number = |key: &str| query.get(key).and_then(|value| value.parse::<u64>().ok());
        let is = |key: &str, wanted: &str| query.get(key).is_some_and(|value| value == wanted);
        Self {
            cols: number("cols").unwrap_or(90).clamp(20, 400) as u32,
            rows: number("rows").unwrap_or(30).clamp(5, 200) as u32,
            history: number("history").unwrap_or(DEFAULT_HISTORY_ROWS as u64).min(1_000_000) as usize,
            snapshot_ok: is("prelude", "snapshot"),
            compress: is("compress", "zstd"),
            side_images: is("images", "webp"),
        }
    }
}

/// A task that ends with the bridge, on every way out of it.
struct Task(JoinHandle<()>);

impl Drop for Task {
    fn drop(&mut self) {
        self.0.abort();
    }
}

fn error_frame(code: &str, message: &str) -> Message {
    Message::Text(json!({"type": "error", "code": code, "message": message}).to_string().into())
}

pub async fn bridge(socket: WebSocket, backend: RexBackend, block_id: String, attach: Attach) -> Result<()> {
    let (mut sink, source) = socket.split();
    if !crate::ghostty::AVAILABLE {
        let _ = sink.send(error_frame("unavailable", "this daemon build has no libghostty-vt")).await;
        return Ok(());
    }
    if !attach.snapshot_ok {
        let _ = sink.send(error_frame("app_update_required", "Rex panes need a Herdr Mobile build that reads snapshots")).await;
        return Ok(());
    }
    let phone_gone = Arc::new(AtomicBool::new(false));
    let (phone_tx, phone_rx) = mpsc::unbounded_channel::<Message>();
    let _phone_reader = Task(tokio::spawn(read_phone(source, phone_tx, phone_gone.clone())));

    let session_id = match backend.session_of_block(&backend.conn().await?, &block_id).await {
        Ok(session) => session,
        Err(error) => {
            let _ = sink.send(error_frame("pane_not_found", &format!("{error:#}"))).await;
            return Err(error);
        }
    };
    let (block, mut data) = Block::open(&backend, session_id, block_id).await?;
    let me = block.conn.welcome.client_id.clone();
    let Attach { cols, rows, history, compress, .. } = attach;
    info!(block_id = %block.block_id, cols, rows, history, compress, client = ?me, "rex terminal bridge started");

    let nonce = data.welcome.nonce;
    let Some((decoded, tail)) = load_snapshot(&mut data, &phone_gone).await? else {
        data.close().await;
        block.disown().await;
        debug!("phone left before the rex snapshot loaded");
        return Ok(());
    };
    let history_total = decoded.history_rows;
    let mut shared = Shared {
        mirror: decoded.terminal,
        splitter: ApcSplitter::new(nonce),
        resync: Some(history),
        granted: history,
        size: (cols, rows),
        size_known: false,
        owner: None,
    };
    let pieces = shared.splitter.feed(&tail);
    apply(&mut shared, pieces, None);
    let shared = Arc::new(Mutex::new(shared));

    let compressor = if compress { Some(Compressor::new().context("zstd stream")?) } else { None };
    let ready = ready_frame(&block.block_id, &attach, history_total, compressor.is_some());
    sink.send(Message::Text(ready.into())).await.context("phone closed before ready")?;

    let wake = Arc::new(Notify::new());
    let (out_tx, out_rx) = mpsc::channel::<Out>(PHONE_QUEUE);
    let (requests_tx, requests_rx) = mpsc::unbounded_channel::<Request>();
    let _rex_reader = Task(tokio::spawn(read_rex(data, shared.clone(), wake.clone(), out_tx, me.clone())));
    let writer = PhoneWriter::new(sink, shared.clone(), wake.clone(), me, compressor, attach.side_images, out_rx, requests_rx);
    let _writer = Task(tokio::spawn(writer.run()));

    let mut controls = PhoneControls { block, shared, wake, requests: requests_tx, owned: false };
    let result = controls.run(phone_rx).await;
    controls.block.disown().await;
    info!("rex terminal bridge for {} ended", controls.block.block_id);
    result
}

/// Phone messages, read from the start: a phone that leaves while the
/// snapshot is still loading (a quick tab switch) must stop the bridge, or
/// every abandoned pane keeps decoding megabytes and starves the one the user
/// landed on.
async fn read_phone(mut source: SplitStream<WebSocket>, messages: mpsc::UnboundedSender<Message>, gone: Arc<AtomicBool>) {
    while let Some(message) = source.next().await {
        match message {
            Ok(Message::Close(_)) | Err(_) => break,
            Ok(message) => {
                if messages.send(message).is_err() {
                    break;
                }
            }
        }
    }
    gone.store(true, Ordering::SeqCst);
}

/// Reads until the attach snapshot decodes. Returns it with the live VT that
/// followed, or `None` when the phone left first.
async fn load_snapshot(data: &mut DataStream, phone_gone: &AtomicBool) -> Result<Option<(Decoded, Vec<u8>)>> {
    let mut buffer: Vec<u8> = Vec::new();
    let mut tried_at = 0usize;
    let started = tokio::time::Instant::now();
    loop {
        if phone_gone.load(Ordering::SeqCst) {
            return Ok(None);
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
            let result = Terminal::decode_with(&attempt, Some(MIRROR_IMAGE_LIMIT));
            (attempt, result)
        })
        .await
        .context("snapshot decode task")?;
        buffer = attempt;
        match result {
            Ok(decoded) => {
                let tail = buffer.split_off(decoded.consumed);
                return Ok(Some((decoded, tail)));
            }
            Err(GhosttyError::Incomplete) => continue,
            Err(error) => return Err(error.into()),
        }
    }
}

fn ready_frame(block_id: &str, attach: &Attach, history_total: usize, compressed: bool) -> String {
    json!({
        "type": "ready",
        "paneId": block_id,
        "cols": attach.cols,
        "rows": attach.rows,
        "encoding": "snapshot",
        "backend": "rex",
        "resumed": false,
        // What the mirror holds. The rows actually sent are in each snapshot
        // header: the cut is page-granular and keeps at least what was asked.
        "historyRows": history_total,
        "historyTruncated": false,
        "historyError": null,
        "visibleOk": true,
        "compression": compressed.then_some("zstd"),
        "ping": true,
    })
    .to_string()
}

/// Rex → mirror (+ phone). Never blocks on the phone.
async fn read_rex(mut data: DataStream, shared: Arc<Mutex<Shared>>, wake: Arc<Notify>, out: mpsc::Sender<Out>, me: Option<String>) {
    loop {
        let chunk = match data.next().await {
            Ok(Some(chunk)) => chunk,
            Ok(None) => break,
            Err(error) => {
                debug!("rex data stream ended: {error:#}");
                break;
            }
        };
        // Scoped: the guard must not live across an await.
        let (exited, needs_wake) = {
            let mut guard = shared.lock_or_recover();
            let pieces = guard.splitter.feed(&chunk);
            let exited = apply(&mut guard, pieces, Some((&out, me.as_deref())));
            (exited, guard.resync.is_some() || guard.size_known)
        };
        if needs_wake {
            wake.notify_one();
        }
        if exited {
            let _ = out.send(Out::Closed("finished")).await;
            break;
        }
    }
    data.close().await;
    let _ = out.send(Out::Closed("closed")).await;
}

/// One Rex block, over a control connection of its own: this phone is one
/// Rex client, so ownership follows it and ends with it.
struct Block {
    conn: RexConn,
    session_id: String,
    block_id: String,
}

impl Block {
    async fn open(backend: &RexBackend, session_id: String, block_id: String) -> Result<(Block, DataStream)> {
        let (events_tx, _events_rx) = mpsc::unbounded_channel::<RexEvent>();
        let conn = RexConn::connect(backend.socket(), "phone", events_tx).await?;
        conn.call("session.attach", json!({"session_id": session_id})).await?;
        let ticket = conn
            .call(
                "data.connect",
                json!({"session_id": session_id, "block_id": block_id, "data_ref_id": "terminal", "subprotocol": super::data::SUBPROTOCOL}),
            )
            .await?;
        let ticket = ticket.get("ticket").and_then(Value::as_str).ok_or_else(|| anyhow!("rex data.connect returned no ticket"))?;
        let block = Block { conn, session_id, block_id };
        // Viewing asks for the size; it only applies when nobody owns the
        // block. No resize from the query: a fresh screen attaches before it
        // has measured (90x30), and agents redraw their whole transcript on
        // every resize. The phone sends its measured grid as soon as it has one.
        if let Err(error) = block.own("request").await {
            debug!("rex own_block request failed: {error:#}");
        }
        let data = DataStream::open(backend.socket(), ticket).await?;
        Ok((block, data))
    }

    async fn own(&self, mode: &str) -> Result<Value> {
        self.conn.call("session.own_block", json!({"session_id": self.session_id, "block_ids": [self.block_id], "mode": mode})).await
    }

    /// Hands the block back. If this fails the desktop keeps the phone's size
    /// until Rex notices the client is gone.
    async fn disown(&self) {
        if let Err(error) = self.conn.call("session.disown_block", json!({"session_id": self.session_id, "block_ids": [self.block_id]})).await {
            warn!("rex disown_block failed: {error:#}");
        }
    }

    async fn write(&self, bytes: &[u8]) -> Result<()> {
        if bytes.is_empty() {
            return Ok(());
        }
        // `write` takes a string; key encodings are ASCII and typed text is
        // UTF-8. Awaiting each write keeps input in order (write is unordered).
        let data = String::from_utf8_lossy(bytes);
        self.conn.block_call("com.superlogical.terminal.write", &self.session_id, &self.block_id, json!({"data": data})).await?;
        Ok(())
    }

    async fn resize(&self, cols: u64, rows: u64) {
        let args = json!({"columns": cols, "rows": rows});
        if let Err(error) = self.conn.block_call("com.superlogical.terminal.resize", &self.session_id, &self.block_id, args).await {
            warn!("rex resize to {cols}x{rows} failed: {error:#}");
        }
    }
}

/// Phone → Rex.
struct PhoneControls {
    block: Block,
    shared: Arc<Mutex<Shared>>,
    wake: Arc<Notify>,
    requests: mpsc::UnboundedSender<Request>,
    owned: bool,
}

impl PhoneControls {
    /// Until the phone leaves or releases the pane. A failed write ends the
    /// bridge, so the phone reattaches instead of typing into nothing.
    async fn run(&mut self, mut messages: mpsc::UnboundedReceiver<Message>) -> Result<()> {
        while let Some(message) = messages.recv().await {
            match message {
                Message::Binary(bytes) => self.input(&bytes).await?,
                Message::Text(text) => {
                    if let Some(pong) = crate::terminal::pong_for(text.as_str()) {
                        let _ = self.requests.send(Request::Pong(pong));
                        continue;
                    }
                    let Ok(value) = serde_json::from_str::<Value>(text.as_str()) else { continue };
                    if value.get("type").and_then(Value::as_str) == Some("release") {
                        break;
                    }
                    self.control(&value).await?;
                }
                _ => {}
            }
        }
        Ok(())
    }

    async fn control(&mut self, value: &Value) -> Result<()> {
        let text = |key: &str| value.get(key).and_then(Value::as_str).unwrap_or("");
        let number = |key: &str| value.get(key).and_then(Value::as_u64);
        match text("type") {
            "images_want" => {
                let hashes = value
                    .get("hashes")
                    .and_then(Value::as_array)
                    .map(|items| items.iter().filter_map(Value::as_str).take(MAX_WANTED).map(str::to_owned).collect())
                    .unwrap_or_default();
                let _ = self.requests.send(Request::Images(hashes));
            }
            "input.text" => self.input(text("text").as_bytes()).await?,
            "input.bytes" => {
                let bytes = base64::engine::general_purpose::STANDARD.decode(text("bytes")).context("invalid input.bytes base64")?;
                self.input(&bytes).await?;
            }
            "resize" => {
                let (cols, rows) = (number("cols").unwrap_or(0), number("rows").unwrap_or(0));
                if cols > 0 && rows > 0 {
                    self.block.resize(cols, rows).await;
                }
            }
            "mouse" => match sgr_mouse(value) {
                Some(bytes) => self.input(bytes.as_bytes()).await?,
                None => self.take_once().await,
            },
            "history" => {
                let rows = number("rows").unwrap_or(DEFAULT_HISTORY_ROWS as u64) as usize;
                {
                    let mut guard = self.shared.lock_or_recover();
                    guard.granted = rows.max(1);
                    guard.resync = Some(guard.resync.unwrap_or(0).max(guard.granted));
                }
                self.wake.notify_one();
            }
            // Scrolling is local on Rex panes; wheel reaches programs as
            // mouse input the engine encodes itself.
            "scroll" | "host_scroll" => {}
            other => debug!("ignoring rex terminal control {other:?}"),
        }
        Ok(())
    }

    async fn input(&mut self, bytes: &[u8]) -> Result<()> {
        self.take_once().await;
        self.block.write(bytes).await
    }

    /// Interacting makes this phone the owner, as Rex's own clients do; the
    /// desktop gets its size back when the phone disowns or disconnects.
    async fn take_once(&mut self) {
        if std::mem::replace(&mut self.owned, true) {
            return;
        }
        if let Err(error) = self.block.own("take").await {
            debug!("rex own_block take failed: {error:#}");
        }
    }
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
    fn the_attach_query_is_bounded_and_opt_in() {
        let query = |pairs: &[(&str, &str)]| pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let plain = Attach::from_query(&query(&[]));
        assert_eq!(plain, Attach { cols: 90, rows: 30, history: DEFAULT_HISTORY_ROWS, snapshot_ok: false, compress: false, side_images: false });
        let asked = Attach::from_query(&query(&[("cols", "9999"), ("rows", "1"), ("history", "99999999"), ("prelude", "snapshot"), ("compress", "zstd"), ("images", "webp")]));
        assert_eq!(asked, Attach { cols: 400, rows: 5, history: 1_000_000, snapshot_ok: true, compress: true, side_images: true });
        assert!(!Attach::from_query(&query(&[("compress", "zlib")])).compress);
    }
}
