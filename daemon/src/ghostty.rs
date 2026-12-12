//! Minimal FFI over the vendored libghostty-vt 1.1 static library: just what
//! the Rex bridge needs to keep a terminal mirror and cut snapshots from it.
//!
//! The mirror decodes Rex's `GHOSTSNP` attach snapshot, follows the live VT
//! stream, and re-encodes a snapshot on demand, optionally with its
//! scrollback trimmed to the newest rows. A `Terminal` is not thread-safe;
//! callers own it behind a mutex and keep each call short.

use std::ffi::c_void;
use std::fmt;

#[cfg(has_ghostty)]
mod sys {
    use std::ffi::c_void;

    pub type Terminal = *mut c_void;
    pub type Decoder = *mut c_void;
    pub type Result = i32;

    pub const SUCCESS: Result = 0;
    pub const DECODER_OPT_RETAIN_CONTINUATION: i32 = 2;
    pub const DECODER_DATA_SOURCE_OFFSET: i32 = 2;
    pub const DECODER_DATA_HISTORY_ROWS_PRIMARY: i32 = 3;
    pub const TERMINAL_OPT_SCROLLBACK_MAX_LINES: i32 = 29;
    pub const DECODER_OPT_KITTY_IMAGE_STORAGE_LIMIT: i32 = 4;
    pub const TERMINAL_OPT_KITTY_IMAGE_STORAGE_LIMIT: i32 = 16;

    extern "C" {
        pub fn ghostty_snapshot_decoder_new_buf(allocator: *const c_void, decoder: *mut Decoder, ptr: *const u8, len: usize) -> Result;
        pub fn ghostty_snapshot_decoder_set(decoder: Decoder, option: i32, value: *const c_void) -> Result;
        pub fn ghostty_snapshot_decoder_decode(decoder: Decoder, terminal: *mut Terminal) -> Result;
        pub fn ghostty_snapshot_decoder_get(decoder: Decoder, data: i32, out: *mut c_void) -> Result;
        pub fn ghostty_snapshot_decoder_free(decoder: Decoder);
        pub fn ghostty_snapshot_encode_alloc(terminal: Terminal, allocator: *const c_void, out_ptr: *mut *mut u8, out_len: *mut usize) -> Result;
        pub fn ghostty_free(allocator: *const c_void, ptr: *mut u8, len: usize);
        pub fn ghostty_terminal_vt_write(terminal: Terminal, data: *const u8, len: usize);
        pub fn ghostty_terminal_set(terminal: Terminal, option: i32, value: *const c_void) -> Result;
        pub fn ghostty_terminal_resize(terminal: Terminal, cols: u16, rows: u16, cell_width_px: u32, cell_height_px: u32) -> Result;
        pub fn ghostty_terminal_free(terminal: Terminal);
    }
}

/// True when this build links libghostty-vt (the Rex backend needs it).
pub const AVAILABLE: bool = cfg!(has_ghostty);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GhosttyError {
    /// The bytes are a prefix of a snapshot, or not a snapshot at all; the
    /// caller decides which by whether more input can still arrive.
    Incomplete,
    Call(&'static str, i32),
    #[cfg_attr(has_ghostty, allow(dead_code))]
    Unavailable,
}

impl fmt::Display for GhosttyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GhosttyError::Incomplete => write!(f, "snapshot incomplete"),
            GhosttyError::Call(name, code) => write!(f, "{name} failed ({code})"),
            GhosttyError::Unavailable => write!(f, "libghostty-vt is not linked into this build"),
        }
    }
}

impl std::error::Error for GhosttyError {}

/// The magic every Ghostty snapshot starts with.
pub const SNAPSHOT_MAGIC: &[u8; 8] = b"GHOSTSNP";

/// A decoded terminal plus where the snapshot ended in the input.
pub struct Decoded {
    pub terminal: Terminal,
    /// Bytes of input the snapshot occupied; anything after is live VT.
    pub consumed: usize,
    pub history_rows: usize,
}

/// An owned libghostty-vt terminal.
pub struct Terminal {
    #[cfg(has_ghostty)]
    raw: sys::Terminal,
}

// The handle is only ever used by one thread at a time (callers wrap it in a
// mutex); libghostty-vt has no thread affinity.
unsafe impl Send for Terminal {}

impl Terminal {
    /// Decodes a snapshot at the start of `bytes`. Continuation tracking is
    /// retained so a mirror that stops mid-sequence can still be encoded.
    pub fn decode(bytes: &[u8]) -> Result<Decoded, GhosttyError> {
        Terminal::decode_with(bytes, None)
    }

    /// [Terminal::decode] with a Kitty image storage limit for the restored
    /// terminal and everything it receives later: the newest images that fit
    /// are kept, older ones are evicted as a live terminal would.
    pub fn decode_with(bytes: &[u8], image_limit: Option<u64>) -> Result<Decoded, GhosttyError> {
        #[cfg(has_ghostty)]
        unsafe {
            if bytes.len() < SNAPSHOT_MAGIC.len() || &bytes[..SNAPSHOT_MAGIC.len()] != SNAPSHOT_MAGIC {
                return Err(GhosttyError::Incomplete);
            }
            let mut decoder: sys::Decoder = std::ptr::null_mut();
            let r = sys::ghostty_snapshot_decoder_new_buf(std::ptr::null(), &mut decoder, bytes.as_ptr(), bytes.len());
            if r != sys::SUCCESS {
                return Err(GhosttyError::Call("snapshot_decoder_new_buf", r));
            }
            let retain = true;
            sys::ghostty_snapshot_decoder_set(decoder, sys::DECODER_OPT_RETAIN_CONTINUATION, &retain as *const bool as *const c_void);
            if let Some(limit) = image_limit.as_ref() {
                sys::ghostty_snapshot_decoder_set(decoder, sys::DECODER_OPT_KITTY_IMAGE_STORAGE_LIMIT, limit as *const u64 as *const c_void);
            }
            let mut raw: sys::Terminal = std::ptr::null_mut();
            let r = sys::ghostty_snapshot_decoder_decode(decoder, &mut raw);
            if r != sys::SUCCESS || raw.is_null() {
                if !raw.is_null() {
                    sys::ghostty_terminal_free(raw);
                }
                sys::ghostty_snapshot_decoder_free(decoder);
                // A truncated snapshot and a malformed one report the same
                // code; the stream reader keeps reading and retries.
                return Err(GhosttyError::Incomplete);
            }
            let mut consumed: usize = 0;
            sys::ghostty_snapshot_decoder_get(decoder, sys::DECODER_DATA_SOURCE_OFFSET, &mut consumed as *mut usize as *mut c_void);
            let mut history_rows: usize = 0;
            sys::ghostty_snapshot_decoder_get(decoder, sys::DECODER_DATA_HISTORY_ROWS_PRIMARY, &mut history_rows as *mut usize as *mut c_void);
            sys::ghostty_snapshot_decoder_free(decoder);
            if consumed == 0 || consumed > bytes.len() {
                consumed = bytes.len();
            }
            if let Some(limit) = image_limit.as_ref() {
                sys::ghostty_terminal_set(raw, sys::TERMINAL_OPT_KITTY_IMAGE_STORAGE_LIMIT, limit as *const u64 as *const c_void);
            }
            Ok(Decoded { terminal: Terminal { raw }, consumed, history_rows })
        }
        #[cfg(not(has_ghostty))]
        {
            let _ = (bytes, image_limit);
            Err(GhosttyError::Unavailable)
        }
    }

    /// Feeds live VT bytes, exactly as the remote terminal received them.
    pub fn write(&mut self, bytes: &[u8]) {
        #[cfg(has_ghostty)]
        unsafe {
            if !bytes.is_empty() {
                sys::ghostty_terminal_vt_write(self.raw, bytes.as_ptr(), bytes.len());
            }
        }
        #[cfg(not(has_ghostty))]
        let _ = bytes;
    }

    /// Applies a size the remote terminal already took (Rex `resize`).
    pub fn resize(&mut self, cols: u16, rows: u16, cell_width_px: u32, cell_height_px: u32) -> Result<(), GhosttyError> {
        #[cfg(has_ghostty)]
        unsafe {
            if cols == 0 || rows == 0 {
                return Ok(());
            }
            let r = sys::ghostty_terminal_resize(self.raw, cols, rows, cell_width_px, cell_height_px);
            if r != sys::SUCCESS {
                return Err(GhosttyError::Call("terminal_resize", r));
            }
            Ok(())
        }
        #[cfg(not(has_ghostty))]
        {
            let _ = (cols, rows, cell_width_px, cell_height_px);
            Err(GhosttyError::Unavailable)
        }
    }

    /// Encodes the whole terminal: screens, history, modes, cursor.
    pub fn encode(&self) -> Result<Vec<u8>, GhosttyError> {
        #[cfg(has_ghostty)]
        unsafe {
            let mut ptr: *mut u8 = std::ptr::null_mut();
            let mut len: usize = 0;
            let r = sys::ghostty_snapshot_encode_alloc(self.raw, std::ptr::null(), &mut ptr, &mut len);
            if r != sys::SUCCESS || ptr.is_null() {
                return Err(GhosttyError::Call("snapshot_encode_alloc", r));
            }
            let out = std::slice::from_raw_parts(ptr, len).to_vec();
            sys::ghostty_free(std::ptr::null(), ptr, len);
            Ok(out)
        }
        #[cfg(not(has_ghostty))]
        Err(GhosttyError::Unavailable)
    }

    /// A snapshot of this terminal whose primary history keeps at least
    /// `min_history_rows` rows (or all of them, when there are fewer), and
    /// the row count it kept. libghostty prunes whole pages, so the cut
    /// searches the scrollback limit for the smallest one that keeps enough
    /// rows, to within a tolerance; doubling the limit sent up to twice the
    /// rows asked for. The mirror itself is not modified.
    pub fn encode_trimmed(&self, min_history_rows: usize) -> Result<(Vec<u8>, usize), GhosttyError> {
        let full = self.encode()?;
        #[cfg(has_ghostty)]
        unsafe {
            let total = Terminal::decode(&full)?.history_rows;
            if total <= min_history_rows {
                return Ok((full, total));
            }
            // Probe on a copy without images: the search decodes and encodes
            // several times, and images made each probe as heavy as the
            // whole snapshot (280-340 ms per cut). Only the chosen limit is
            // applied to the full copy.
            let text_only = Terminal::decode_with(&full, Some(0))?.terminal.encode()?;
            let trim = |source: &[u8], limit: usize| -> Result<(Vec<u8>, usize), GhosttyError> {
                let copy = Terminal::decode(source)?;
                let r = sys::ghostty_terminal_set(copy.terminal.raw, sys::TERMINAL_OPT_SCROLLBACK_MAX_LINES, &limit as *const usize as *const c_void);
                if r != sys::SUCCESS {
                    return Err(GhosttyError::Call("terminal_set(scrollback_max_lines)", r));
                }
                let trimmed = copy.terminal.encode()?;
                let kept = Terminal::decode(&trimmed)?.history_rows;
                Ok((trimmed, kept))
            };
            let target = min_history_rows.max(1);
            let tolerance = (target / 8).max(64);
            let mut chosen: Option<usize> = None;
            let (mut lo, mut hi) = (target, total);
            while lo <= hi {
                let mid = lo + (hi - lo) / 2;
                let (_, kept) = trim(&text_only, mid)?;
                if kept >= target {
                    chosen = Some(mid);
                    if kept - target <= tolerance || mid == lo {
                        break;
                    }
                    hi = mid - 1;
                } else {
                    lo = mid + 1;
                }
            }
            let best = match chosen {
                Some(limit) => Some(trim(&full, limit)?),
                None => None,
            };
            Ok(best.unwrap_or((full, total)))
        }
        #[cfg(not(has_ghostty))]
        {
            let _ = (full, min_history_rows);
            Err(GhosttyError::Unavailable)
        }
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        #[cfg(has_ghostty)]
        unsafe {
            if !self.raw.is_null() {
                sys::ghostty_terminal_free(self.raw);
            }
        }
    }
}

// Keeps the import used when the library is absent.
#[allow(dead_code)]
fn _unused(_: *const c_void) {}

#[cfg(all(test, has_ghostty))]
mod tests {
    use super::*;

    fn fixture() -> Vec<u8> {
        std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/rex-seed/seq5000.data.bin")).unwrap()
    }

    #[test]
    fn decodes_a_rex_attach_snapshot_and_finds_the_live_tail() {
        let bytes = fixture();
        let decoded = Terminal::decode(&bytes).unwrap();
        assert!(decoded.history_rows >= 4970, "history {}", decoded.history_rows);
        assert!(decoded.consumed < bytes.len(), "the capture has VT after the snapshot");
    }

    #[test]
    fn a_prefix_is_incomplete_not_a_crash() {
        let bytes = fixture();
        for cut in [0, 4, 8, 100, bytes.len() / 2] {
            assert_eq!(Terminal::decode(&bytes[..cut]).err(), Some(GhosttyError::Incomplete), "cut {cut}");
        }
    }

    #[test]
    fn trimmed_snapshot_keeps_only_the_newest_history() {
        let bytes = fixture();
        let mut decoded = Terminal::decode(&bytes).unwrap();
        decoded.terminal.write(&bytes[decoded.consumed..]);
        let full = decoded.terminal.encode().unwrap();
        let (trimmed, kept) = decoded.terminal.encode_trimmed(500).unwrap();
        assert!(trimmed.len() < full.len(), "trimmed {} full {}", trimmed.len(), full.len());
        let back = Terminal::decode(&trimmed).unwrap();
        assert_eq!(back.history_rows, kept);
        // At least what was asked for, never the whole history.
        assert!(kept >= 500 && kept < 4970, "rows {kept}");
        // Asking for more than exists returns everything.
        let (_, all) = decoded.terminal.encode_trimmed(1_000_000).unwrap();
        assert!(all >= 4970);
        // The mirror is untouched by trimming.
        let again = Terminal::decode(&decoded.terminal.encode().unwrap()).unwrap();
        assert!(again.history_rows >= 4970);
    }

    #[test]
    fn trimming_stays_close_to_the_rows_asked_for() {
        let bytes = fixture();
        let mut decoded = Terminal::decode(&bytes).unwrap();
        decoded.terminal.write(&bytes[decoded.consumed..]);
        for want in [500usize, 1000, 2000] {
            let (_, kept) = decoded.terminal.encode_trimmed(want).unwrap();
            // Whole pages only: 573 rows per page in this capture, so the
            // cut lands within one page of the ask (2000 -> 2113; doubling
            // the limit kept 3654).
            assert!(kept >= want && kept < want + 600, "asked {want}, kept {kept}");
        }
    }

    /// Kitty graphics transmission of a solid RGBA image, in 4 KiB chunks.
    fn kitty_image(id: u32, side: u32) -> Vec<u8> {
        use base64::Engine;
        let pixels = vec![0x7fu8; (side * side * 4) as usize];
        let data = base64::engine::general_purpose::STANDARD.encode(pixels);
        let chunks: Vec<&[u8]> = data.as_bytes().chunks(4096).collect();
        let mut out = Vec::new();
        for (index, chunk) in chunks.iter().enumerate() {
            let more = if index + 1 < chunks.len() { 1 } else { 0 };
            let head = if index == 0 { format!("a=t,f=32,s={side},v={side},i={id},q=2,m={more}") } else { format!("m={more}") };
            out.extend_from_slice(format!("\x1b_G{head};").as_bytes());
            out.extend_from_slice(chunk);
            out.extend_from_slice(b"\x1b\\");
        }
        out
    }

    #[test]
    fn an_image_budget_keeps_snapshots_small() {
        let bytes = fixture();
        let mut plain = Terminal::decode(&bytes).unwrap().terminal;
        let mut budgeted = Terminal::decode_with(&bytes, Some(2 << 20)).unwrap().terminal;
        // Four 1 MiB images, as an agent that draws pictures leaves behind.
        for id in 1..=4 {
            let image = kitty_image(id, 512);
            plain.write(&image);
            budgeted.write(&image);
        }
        let text = Terminal::decode(&bytes).unwrap().terminal.encode().unwrap().len();
        let heavy = plain.encode().unwrap().len();
        let light = budgeted.encode().unwrap().len();
        assert!(heavy > text + (3 << 20), "images are stored: {heavy} vs text {text}");
        assert!(light <= text + (2 << 20) + 4096, "budget holds: {light} vs text {text}");
        // A snapshot restored under a budget drops the excess as well.
        let restored = Terminal::decode_with(&plain.encode().unwrap(), Some(2 << 20)).unwrap().terminal;
        assert!(restored.encode().unwrap().len() <= text + (2 << 20) + 4096);
    }
}
