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
            Ok(Decoded { terminal: Terminal { raw }, consumed, history_rows })
        }
        #[cfg(not(has_ghostty))]
        {
            let _ = bytes;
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

    /// A snapshot of this terminal whose primary scrollback keeps at least
    /// the newest `min_history_rows` rows (or all of them, when there are
    /// fewer), and the row count it kept. libghostty prunes whole pages, and
    /// a page can hold thousands of short rows (measured: a 500-row limit on
    /// 3,000 rows of `seq` left 113), so the limit doubles until enough rows
    /// survive. The mirror itself is not modified.
    pub fn encode_trimmed(&self, min_history_rows: usize) -> Result<(Vec<u8>, usize), GhosttyError> {
        let full = self.encode()?;
        #[cfg(has_ghostty)]
        unsafe {
            let total = Terminal::decode(&full)?.history_rows;
            if total <= min_history_rows {
                return Ok((full, total));
            }
            let mut limit = min_history_rows.max(1);
            loop {
                let copy = Terminal::decode(&full)?;
                let r = sys::ghostty_terminal_set(copy.terminal.raw, sys::TERMINAL_OPT_SCROLLBACK_MAX_LINES, &limit as *const usize as *const c_void);
                if r != sys::SUCCESS {
                    return Err(GhosttyError::Call("terminal_set(scrollback_max_lines)", r));
                }
                let trimmed = copy.terminal.encode()?;
                let kept = Terminal::decode(&trimmed)?.history_rows;
                if kept >= min_history_rows || limit >= total {
                    return Ok((trimmed, kept));
                }
                limit = limit.saturating_mul(2);
            }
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
}
