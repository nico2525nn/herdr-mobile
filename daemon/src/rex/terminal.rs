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

use crate::sync::MutexExt;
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
use crate::ghostty::{GhosttyError, ScreenImage, Terminal};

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
/// Most image bytes one phone snapshot carries. Only images still placed in
/// the kept rows go (an OMP pane held 18.4 MB of images, nearly all of them
/// no longer on screen, beside 54 KB of text).
pub const PHONE_IMAGE_CAP: u64 = 8 << 20;
/// The largest attach snapshot we accept from Rex (its own cap is 64 MiB).
const MAX_SNAPSHOT: usize = 80 << 20;

/// Queued live output merged into one frame, at most (never waited for).
const COALESCE_MAX: usize = 128 << 10;
/// zstd level for the phone stream. Measured on live Rex panes: level 3 cut
/// a codex answer to 12% (per-frame zlib: 49%), a shell session to 8.6%, at
/// 0.6 ms for the worst frame; higher levels gain ~1 point at 3x the CPU.
const ZSTD_LEVEL: i32 = 3;
/// WebP quality for images sent beside a snapshot. Measured on 800x450
/// images: a photo went from 755 KB (zstd of its pixels) to 14 KB, a UI
/// screenshot from 54 KB to 14 KB.
const WEBP_QUALITY: f32 = 80.0;
/// Most images one `images_want` may ask for.
const MAX_WANTED: usize = 64;

/// Content key of a lifted image: the phone caches by it across sessions.
fn image_hash(image: &ScreenImage) -> String {
    crate::ghostty::rgba_hash(image.width, image.height, &image.rgba)
}

/// One connection's zstd stream. Each chunk is flushed, so the phone decodes
/// it completely with the window of the chunks before it.
struct Compressor {
    context: zstd::zstd_safe::CCtx<'static>,
    scratch: Vec<u8>,
}

impl Compressor {
    fn new() -> std::io::Result<Self> {
        let mut context = zstd::zstd_safe::CCtx::create();
        context.set_parameter(zstd::zstd_safe::CParameter::CompressionLevel(ZSTD_LEVEL)).map_err(zstd_error)?;
        Ok(Self { context, scratch: vec![0; 64 << 10] })
    }

    fn chunk(&mut self, data: &[u8]) -> std::io::Result<Vec<u8>> {
        use zstd::zstd_safe::{zstd_sys::ZSTD_EndDirective, InBuffer, OutBuffer};
        let mut out = Vec::with_capacity(data.len() / 4 + 64);
        let mut input = InBuffer::around(data);
        loop {
            let mut sink = OutBuffer::around(&mut self.scratch[..]);
            let remaining = self
                .context
                .compress_stream2(&mut sink, &mut input, ZSTD_EndDirective::ZSTD_e_flush)
                .map_err(zstd_error)?;
            let written = sink.pos();
            out.extend_from_slice(&self.scratch[..written]);
            if remaining == 0 && input.pos() == data.len() {
                return Ok(out);
            }
        }
    }
}

fn zstd_error(code: usize) -> std::io::Error {
    std::io::Error::other(zstd::zstd_safe::get_error_name(code))
}

enum Out {
    Bytes(Vec<u8>),
    Text(String),
}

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

pub async fn bridge(socket: WebSocket, backend: RexBackend, block_id: String, attach: Attach) -> Result<()> {
    let Attach { cols, rows, history, snapshot_ok, compress, side_images } = attach;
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
    if let Err(error) = conn
        .call("session.own_block", json!({"session_id": session_id, "block_ids": [block_id], "mode": "request"}))
        .await
    {
        debug!("rex own_block request failed: {error:#}");
    }

    info!(%block_id, cols, rows, history, compress, client = ?my_client, "rex terminal bridge started");
    let mut data = DataStream::open(backend.socket(), &ticket).await?;
    let nonce = data.welcome.nonce;

    // Read until the attach snapshot decodes; what follows is live VT.
    let mut buffer: Vec<u8> = Vec::new();
    let mut tried_at = 0usize;
    let started = tokio::time::Instant::now();
    let decoded = loop {
        if left() {
            data.close().await;
            disown(&conn, &session_id, &block_id).await;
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
            let result = Terminal::decode_with(&attempt, Some(MIRROR_IMAGE_LIMIT));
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
        let mut guard = shared.lock_or_recover();
        let pieces = guard.splitter.feed(&tail);
        apply(&mut guard, pieces, None);
    }

    let mut compressor = if compress { Some(Compressor::new().context("zstd stream")?) } else { None };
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
        "compression": compressor.as_ref().map(|_| "zstd"),
        "ping": true,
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
                        let mut guard = shared.lock_or_recover();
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

    // Images the phone asks for, and their WebP encodes (made off the writer
    // so live output never waits on an encoder).
    let (want_tx, mut want_rx) = mpsc::unbounded_channel::<Vec<String>>();
    let (encoded_tx, mut encoded_rx) = mpsc::unbounded_channel::<(Value, Vec<u8>)>();
    let (pong_tx, mut pong_rx) = mpsc::unbounded_channel::<String>();
    let lift = side_images && compressor.is_some();

    // Phone writer: re-cuts on demand, otherwise forwards in order.
    let writer = {
        let shared = shared.clone();
        let wake = wake.clone();
        let my_client = my_client.clone();
        tokio::spawn(async move {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
            while !shared.lock_or_recover().size_known && tokio::time::Instant::now() < deadline {
                let _ = tokio::time::timeout_at(deadline, wake.notified()).await;
            }
            let mut held: Option<Out> = None;
            let mut lifted: std::collections::HashMap<String, ScreenImage> = std::collections::HashMap::new();
            loop {
                let pending = shared.lock_or_recover().resync;
                if let Some(rows) = pending {
                    // Everything queued is already inside the mirror, except
                    // the stream's end: a `closed` dropped here left the phone
                    // waiting on a pane whose program had exited.
                    let mut closing: Option<String> = None;
                    while let Some(out) = held.take().or_else(|| out_rx.try_recv().ok()) {
                        if let Out::Text(text) = out {
                            if text.contains("\"closed\"") {
                                closing = Some(text);
                            }
                        }
                    }
                    let Some(cut) = cut_snapshot(&shared, rows, lift, &mut compressor, my_client.as_deref()).await else {
                        break;
                    };
                    if sink.send(Message::Text(cut.size.into())).await.is_err()
                        || sink.send(Message::Text(cut.header.into())).await.is_err()
                        || sink.send(Message::Binary(cut.frame.into())).await.is_err()
                    {
                        break;
                    }
                    // One item per image id: two ids with the same pixels share a
                    // hash, and each needs its own fill.
                    let items: Vec<Value> = cut
                        .images
                        .iter()
                        .map(|(hash, image)| json!({"id": image.id, "hash": hash, "width": image.width, "height": image.height}))
                        .collect();
                    lifted = cut.images.into_iter().collect();
                    if !items.is_empty() && sink.send(Message::Text(json!({"type": "images", "items": items}).to_string().into())).await.is_err() {
                        break;
                    }
                    if let Some(text) = closing {
                        let _ = sink.send(Message::Text(text.into())).await;
                        break;
                    }
                    continue;
                }
                let out = match held.take() {
                    Some(out) => Some(out),
                    None => tokio::select! {
                        out = out_rx.recv() => match out {
                            Some(out) => Some(out),
                            None => break,
                        },
                        _ = wake.notified() => None,
                        Some(hashes) = want_rx.recv() => {
                            for hash in hashes.into_iter().take(MAX_WANTED) {
                                let Some(image) = lifted.remove(&hash) else { continue };
                                let tx = encoded_tx.clone();
                                tokio::task::spawn_blocking(move || {
                                    let _ = tx.send(side_image(&hash, &image));
                                });
                            }
                            None
                        }
                        Some(pong) = pong_rx.recv() => {
                            if sink.send(Message::Text(pong.into())).await.is_err() {
                                break;
                            }
                            None
                        }
                        Some((header, webp)) = encoded_rx.recv() => {
                            let Some(stream) = compressor.as_mut() else { continue };
                            let packed = match stream.chunk(&webp) {
                                Ok(packed) => packed,
                                Err(error) => {
                                    warn!("rex image compression failed: {error}");
                                    break;
                                }
                            };
                            info!(bytes = webp.len(), "rex image sent");
                            if sink.send(Message::Text(header.to_string().into())).await.is_err()
                                || sink.send(Message::Binary(packed.into())).await.is_err()
                            {
                                break;
                            }
                            None
                        }
                    },
                };
                let Some(out) = out else { continue };
                let message = match out {
                    Out::Bytes(mut bytes) => {
                        // Merge what is already queued (never wait for more):
                        // fewer frames, and a better ratio when compressed.
                        while bytes.len() < COALESCE_MAX && shared.lock_or_recover().resync.is_none() {
                            match out_rx.try_recv() {
                                Ok(Out::Bytes(more)) => bytes.extend_from_slice(&more),
                                Ok(other) => {
                                    held = Some(other);
                                    break;
                                }
                                Err(_) => break,
                            }
                        }
                        // A one-byte frame (a keystroke echo) goes raw: a
                        // compressed chunk is never one byte, and zstd loses
                        // its match history after a flushed one-byte block
                        // (measured: the next redraw cost 164 B, not 11 B).
                        let stream = compressor.as_mut().filter(|_| bytes.len() > 1);
                        match stream.map(|stream| stream.chunk(&bytes)) {
                            Some(Ok(packed)) => Message::Binary(packed.into()),
                            Some(Err(error)) => {
                                warn!("rex output compression failed: {error}");
                                break;
                            }
                            None => Message::Binary(bytes.into()),
                        }
                    }
                    Out::Text(text) => Message::Text(text.into()),
                };
                let closing = matches!(&message, Message::Text(t) if t.as_str().contains("\"closed\""));
                if sink.send(message).await.is_err() || closing {
                    break;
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
        if let Some(pong) = crate::terminal::pong_for(text.as_str()) {
            let _ = pong_tx.send(pong);
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(text.as_str()) else { continue };
        match value.get("type").and_then(Value::as_str).unwrap_or("") {
            "images_want" => {
                let hashes: Vec<String> = value
                    .get("hashes")
                    .and_then(Value::as_array)
                    .map(|items| items.iter().filter_map(Value::as_str).take(MAX_WANTED).map(str::to_owned).collect())
                    .unwrap_or_default();
                let _ = want_tx.send(hashes);
            }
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
                    if let Err(error) = conn
                        .block_call("com.superlogical.terminal.resize", &session_id, &block_id, json!({"columns": cols, "rows": rows}))
                        .await
                    {
                        warn!("rex resize to {cols}x{rows} failed: {error:#}");
                    }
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
                    let mut guard = shared.lock_or_recover();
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
    disown(&conn, &session_id, &block_id).await;
    reader.abort();
    writer.abort();
    phone_reader.abort();
    info!("rex terminal bridge for {block_id} ended");
    Ok(())
}

/// A snapshot ready to send: the size frame, the header, and the (maybe
/// compressed) snapshot frame, plus the images lifted out of it.
struct Cut {
    size: String,
    header: String,
    frame: Vec<u8>,
    images: Vec<(String, ScreenImage)>,
}

/// Cuts a snapshot with `rows` history rows from the mirror. The mirror lock
/// is held for the encode only (the data reader feeds the mirror under it),
/// and the work runs off the runtime threads: a snapshot with images runs to
/// megabytes. `None` ends the bridge.
async fn cut_snapshot(shared: &Arc<Mutex<Shared>>, rows: usize, lift: bool, compressor: &mut Option<Compressor>, me: Option<&str>) -> Option<Cut> {
    let started = std::time::Instant::now();
    let mirror = shared.clone();
    let stream = compressor.take();
    let (stream, result) = tokio::task::spawn_blocking(move || {
        let (full, (cols, rows_now), owner) = {
            let mut guard = mirror.lock_or_recover();
            let full = guard.mirror.encode();
            guard.resync = None;
            (full, guard.size, guard.owner.clone())
        };
        let mut stream = stream;
        let result = full
            .and_then(|full| Terminal::cut_for_phone(&full, rows, PHONE_IMAGE_CAP, lift))
            .map_err(|error| format!("cut: {error}"))
            .and_then(|cut| {
                let raw_len = cut.bytes.len();
                let frame = match stream.as_mut() {
                    Some(stream) => stream.chunk(&cut.bytes).map_err(|error| format!("compression: {error}"))?,
                    None => cut.bytes,
                };
                let images = cut.images.into_iter().map(|image| (image_hash(&image), image)).collect();
                Ok((cols, rows_now, owner, raw_len, cut.history_rows, frame, images))
            });
        (stream, result)
    })
    .await
    .ok()?;
    *compressor = stream;
    let (cols, rows_now, owner, raw_len, kept, frame, images) = match result {
        Ok(cut) => cut,
        Err(error) => {
            warn!("rex snapshot {error}");
            return None;
        }
    };
    info!(bytes = raw_len, sent = frame.len(), kept, requested = rows, ms = started.elapsed().as_millis() as u64, "rex snapshot cut");
    Some(Cut {
        // Size first: the phone sizes its engine and buffers for the grid
        // before the snapshot that has that grid lands.
        size: size_frame(cols, rows_now, owner.as_deref(), me),
        header: json!({"type": "snapshot", "bytes": raw_len, "historyRows": kept, "requestedRows": rows}).to_string(),
        frame,
        images,
    })
}

/// The header and file sent for a lifted image the phone asked for: the
/// program's own PNG when it is the smaller file (small flat images), else a
/// WebP of the pixels.
fn side_image(hash: &str, image: &ScreenImage) -> (Value, Vec<u8>) {
    let webp = webp::Encoder::from_rgba(&image.rgba, image.width, image.height).encode(WEBP_QUALITY).to_vec();
    let png = crate::ghostty::original_png(hash);
    let png_len = png.as_ref().map(|png| png.len());
    let (format, bytes) = match png {
        Some(png) if png.len() <= webp.len() => ("png", png.as_ref().clone()),
        _ => ("webp", webp),
    };
    info!(format, sent = bytes.len(), png = ?png_len, rgba = image.rgba.len(), "rex image encoded");
    let header = json!({
        "type": "image", "hash": hash, "id": image.id, "format": format,
        "width": image.width, "height": image.height, "bytes": bytes.len(),
    });
    (header, bytes)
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

/// Hands the block back. If this fails the desktop keeps the phone's size
/// until Rex notices the client is gone.
async fn disown(conn: &RexConn, session_id: &str, block_id: &str) {
    if let Err(error) = conn.call("session.disown_block", json!({"session_id": session_id, "block_ids": [block_id]})).await {
        warn!("rex disown_block failed: {error:#}");
    }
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
    fn the_attach_query_is_bounded_and_opt_in() {
        let query = |pairs: &[(&str, &str)]| pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let plain = Attach::from_query(&query(&[]));
        assert_eq!(plain, Attach { cols: 90, rows: 30, history: DEFAULT_HISTORY_ROWS, snapshot_ok: false, compress: false, side_images: false });
        let asked = Attach::from_query(&query(&[("cols", "9999"), ("rows", "1"), ("history", "99999999"), ("prelude", "snapshot"), ("compress", "zstd"), ("images", "webp")]));
        assert_eq!(asked, Attach { cols: 400, rows: 5, history: 1_000_000, snapshot_ok: true, compress: true, side_images: true });
        assert!(!Attach::from_query(&query(&[("compress", "zlib")])).compress);
    }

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

    #[test]
    fn every_chunk_decodes_alone_and_later_redraws_cost_little() {
        let mut stream = Compressor::new().unwrap();
        let mut decoder = zstd::stream::raw::Decoder::new().unwrap();
        let mut decode = |packed: &[u8]| {
            use zstd::stream::raw::{InBuffer, Operation, OutBuffer};
            let mut out = vec![0u8; 1 << 20];
            let mut input = InBuffer::around(packed);
            let mut sink = OutBuffer::around(&mut out[..]);
            decoder.run(&mut input, &mut sink).unwrap();
            assert_eq!(input.pos(), packed.len());
            let n = sink.pos();
            out.truncate(n);
            out
        };
        let screen: Vec<u8> = (0..40).flat_map(|row| format!("\x1b[{row};1H\x1b[32mrow {row} of a status screen\x1b[0m").into_bytes()).collect();
        let first = stream.chunk(&screen).unwrap();
        assert_eq!(decode(&first), screen, "a flushed chunk decodes without the next one");
        let edit = stream.chunk(b"\x08 \x08").unwrap();
        assert_eq!(decode(&edit), b"\x08 \x08");
        let again = stream.chunk(&screen).unwrap();
        assert_eq!(decode(&again), screen);
        assert!(again.len() * 10 < first.len(), "a repeated redraw costs {} bytes, the first {}", again.len(), first.len());
    }
}
