//! The daemon → phone half of the Rex terminal bridge: one ordered stream of
//! snapshots, live output, images and pongs, compressed in send order.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket};
use futures_util::stream::SplitSink;
use futures_util::SinkExt;
use serde_json::{json, Value};
use tokio::sync::{mpsc, Notify};
use tracing::{info, warn};

use super::mirror::{size_frame, Shared};
use super::terminal::MAX_WANTED;
use crate::ghostty::{ScreenImage, Terminal};
use crate::sync::MutexExt;

/// Most image bytes one phone snapshot carries. Only images still placed in
/// the kept rows go (an OMP pane held 18.4 MB of images, nearly all of them
/// no longer on screen, beside 54 KB of text).
pub const PHONE_IMAGE_CAP: u64 = 8 << 20;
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

/// Content key of a lifted image: the phone caches by it across sessions.
fn image_hash(image: &ScreenImage) -> String {
    crate::ghostty::rgba_hash(image.width, image.height, &image.rgba)
}

/// One connection's zstd stream. Each chunk is flushed, so the phone decodes
/// it completely with the window of the chunks before it.
pub(super) struct Compressor {
    context: zstd::zstd_safe::CCtx<'static>,
    scratch: Vec<u8>,
}

impl Compressor {
    pub(super) fn new() -> std::io::Result<Self> {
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

/// What the mirror side queues for the phone.
pub(super) enum Out {
    Bytes(Vec<u8>),
    Text(String),
    /// The stream is over; nothing follows it.
    Closed(&'static str),
}

/// The bridge is over: the phone left, or its stream can no longer be kept
/// consistent.
struct Ended;

/// Requests from the phone's own messages that the writer answers in order.
pub(super) enum Request {
    Pong(String),
    /// Hashes of lifted images to send.
    Images(Vec<String>),
}

pub(super) struct PhoneWriter {
    sink: SplitSink<WebSocket, Message>,
    shared: Arc<Mutex<Shared>>,
    wake: Arc<Notify>,
    /// This phone's Rex client id, to tell its ownership from another's.
    me: Option<String>,
    compressor: Option<Compressor>,
    /// Images travel beside the snapshot instead of inside it.
    lift: bool,
    live: mpsc::Receiver<Out>,
    requests: mpsc::UnboundedReceiver<Request>,
    /// Encoded images; made off the writer so live output never waits on one.
    encoded_tx: mpsc::UnboundedSender<(Value, Vec<u8>)>,
    encoded: mpsc::UnboundedReceiver<(Value, Vec<u8>)>,
    /// Taken from `live` while merging output, still to be sent.
    held: Option<Out>,
    /// Images of the last snapshot the phone has not asked for yet.
    lifted: HashMap<String, ScreenImage>,
}

impl PhoneWriter {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        sink: SplitSink<WebSocket, Message>,
        shared: Arc<Mutex<Shared>>,
        wake: Arc<Notify>,
        me: Option<String>,
        compressor: Option<Compressor>,
        side_images: bool,
        live: mpsc::Receiver<Out>,
        requests: mpsc::UnboundedReceiver<Request>,
    ) -> Self {
        let (encoded_tx, encoded) = mpsc::unbounded_channel();
        let lift = side_images && compressor.is_some();
        Self { sink, shared, wake, me, compressor, lift, live, requests, encoded_tx, encoded, held: None, lifted: HashMap::new() }
    }

    /// Re-cuts on demand, otherwise forwards in order, until the stream ends
    /// or the phone leaves.
    pub(super) async fn run(mut self) {
        self.wait_for_size().await;
        while self.step().await.is_ok() {}
        let _ = self.sink.close().await;
    }

    async fn wait_for_size(&self) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
        while !self.shared.lock_or_recover().size_known && tokio::time::Instant::now() < deadline {
            let _ = tokio::time::timeout_at(deadline, self.wake.notified()).await;
        }
    }

    async fn step(&mut self) -> Result<(), Ended> {
        let pending = self.shared.lock_or_recover().resync;
        if let Some(rows) = pending {
            return self.recut(rows).await;
        }
        if let Some(out) = self.held.take() {
            return self.forward(out).await;
        }
        tokio::select! {
            out = self.live.recv() => self.forward(out.ok_or(Ended)?).await,
            _ = self.wake.notified() => Ok(()),
            Some(request) = self.requests.recv() => match request {
                Request::Pong(pong) => self.send_text(pong).await,
                Request::Images(hashes) => {
                    self.encode_images(hashes);
                    Ok(())
                }
            },
            Some((header, image)) = self.encoded.recv() => self.send_image(header, image).await,
        }
    }

    async fn send_text(&mut self, text: String) -> Result<(), Ended> {
        self.sink.send(Message::Text(text.into())).await.map_err(|_| Ended)
    }

    async fn send_binary(&mut self, bytes: Vec<u8>) -> Result<(), Ended> {
        self.sink.send(Message::Binary(bytes.into())).await.map_err(|_| Ended)
    }

    async fn send_closed(&mut self, reason: &str) -> Result<(), Ended> {
        let _ = self.send_text(json!({"type": "closed", "reason": reason}).to_string()).await;
        Err(Ended)
    }

    /// Replaces the phone's screen with a fresh snapshot of the mirror.
    async fn recut(&mut self, rows: usize) -> Result<(), Ended> {
        // Everything queued is already inside the mirror, except the stream's
        // end: a `closed` dropped here left the phone waiting on a pane whose
        // program had exited. The first one carries the real reason.
        let mut closing = None;
        while let Some(out) = self.held.take().or_else(|| self.live.try_recv().ok()) {
            if let Out::Closed(reason) = out {
                closing.get_or_insert(reason);
            }
        }
        let cut = cut_snapshot(&self.shared, rows, self.lift, &mut self.compressor, self.me.as_deref()).await.ok_or(Ended)?;
        self.send_text(cut.size).await?;
        self.send_text(cut.header).await?;
        self.send_binary(cut.frame).await?;
        // One item per image id: two ids with the same pixels share a hash,
        // and each needs its own fill.
        let items: Vec<Value> = cut
            .images
            .iter()
            .map(|(hash, image)| json!({"id": image.id, "hash": hash, "width": image.width, "height": image.height}))
            .collect();
        self.lifted = cut.images.into_iter().collect();
        if !items.is_empty() {
            self.send_text(json!({"type": "images", "items": items}).to_string()).await?;
        }
        match closing {
            Some(reason) => self.send_closed(reason).await,
            None => Ok(()),
        }
    }

    async fn forward(&mut self, out: Out) -> Result<(), Ended> {
        match out {
            Out::Text(text) => self.send_text(text).await,
            Out::Closed(reason) => self.send_closed(reason).await,
            Out::Bytes(bytes) => {
                let bytes = self.merge_queued(bytes);
                // A one-byte frame (a keystroke echo) goes raw: a compressed
                // chunk is never one byte, and zstd loses its match history
                // after a flushed one-byte block (measured: the next redraw
                // cost 164 B, not 11 B).
                let packed = match self.compressor.as_mut().filter(|_| bytes.len() > 1) {
                    Some(stream) => stream.chunk(&bytes).map_err(|error| {
                        warn!("rex output compression failed: {error}");
                        Ended
                    })?,
                    None => bytes,
                };
                self.send_binary(packed).await
            }
        }
    }

    /// Merges output that is already queued (never waits for more): fewer
    /// frames, and a better ratio when compressed.
    fn merge_queued(&mut self, mut bytes: Vec<u8>) -> Vec<u8> {
        while bytes.len() < COALESCE_MAX && self.shared.lock_or_recover().resync.is_none() {
            match self.live.try_recv() {
                Ok(Out::Bytes(more)) => bytes.extend_from_slice(&more),
                Ok(other) => {
                    self.held = Some(other);
                    break;
                }
                Err(_) => break,
            }
        }
        bytes
    }

    fn encode_images(&mut self, hashes: Vec<String>) {
        for hash in hashes.into_iter().take(MAX_WANTED) {
            let Some(image) = self.lifted.remove(&hash) else { continue };
            let tx = self.encoded_tx.clone();
            tokio::task::spawn_blocking(move || {
                let _ = tx.send(side_image(&hash, &image));
            });
        }
    }

    async fn send_image(&mut self, header: Value, image: Vec<u8>) -> Result<(), Ended> {
        let Some(stream) = self.compressor.as_mut() else { return Ok(()) };
        let packed = stream.chunk(&image).map_err(|error| {
            warn!("rex image compression failed: {error}");
            Ended
        })?;
        info!(bytes = image.len(), "rex image sent");
        self.send_text(header.to_string()).await?;
        self.send_binary(packed).await
    }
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

#[cfg(test)]
mod tests {
    use super::*;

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
