//! The bridge's libghostty mirror of a Rex block, and the rule that keeps it
//! and the phone consistent: feeding a piece and deciding whether to forward
//! it happen under one lock.

use serde_json::{json, Value};
use tokio::sync::mpsc;
use tracing::debug;

use super::data::{ApcSplitter, Piece};
use super::phone::Out;
use crate::ghostty::Terminal;

pub(super) struct Shared {
    pub(super) mirror: Terminal,
    pub(super) splitter: ApcSplitter,
    /// `Some(rows)`: stop forwarding; the writer re-cuts with `rows` history.
    pub(super) resync: Option<usize>,
    /// History rows the phone last asked for; a backpressure re-cut keeps
    /// them so a slow link never takes back history the phone already has.
    pub(super) granted: usize,
    pub(super) size: (u32, u32),
    /// Rex sends the real grid in a `resize` right after the snapshot; the
    /// first cut waits for it so the phone never sizes for a guess.
    pub(super) size_known: bool,
    pub(super) owner: Option<String>,
}

/// Applies pieces to the mirror and, unless a re-cut is pending, queues them
/// for the phone. Returns true when the program exited.
pub(super) fn apply(shared: &mut Shared, pieces: Vec<Piece>, phone: Option<(&mpsc::Sender<Out>, Option<&str>)>) -> bool {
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

pub(super) fn size_frame(cols: u32, rows: u32, owner: Option<&str>, me: Option<&str>) -> String {
    json!({"type": "size", "cols": cols, "rows": rows, "owner": owner.is_some() && owner == me}).to_string()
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
