//! Minimal FFI over the vendored libghostty-vt 1.1 static library: just what
//! the Rex bridge needs to keep a terminal mirror and cut snapshots from it.
//!
//! The mirror decodes Rex's `GHOSTSNP` attach snapshot, follows the live VT
//! stream, and re-encodes a snapshot on demand, optionally with its
//! scrollback trimmed to the newest rows. A `Terminal` is not thread-safe;
//! callers own it behind a mutex and keep each call short.

use crate::sync::MutexExt;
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
    pub const TERMINAL_DATA_KITTY_GRAPHICS: i32 = 30;
    pub const KITTY_DATA_PLACEMENT_ITERATOR: i32 = 1;
    pub const KITTY_PLACEMENT_DATA_IMAGE_ID: i32 = 1;
    pub const KITTY_IMAGE_DATA_EXPECTED_LEN: i32 = 8;
    pub const TERMINAL_DATA_ACTIVE_SCREEN: i32 = 6;
    pub const TERMINAL_DATA_SCROLLBACK_ROWS: i32 = 15;
    pub const TERMINAL_DATA_VT_GROUND: i32 = 38;
    pub const SCREEN_PRIMARY: i32 = 0;
    pub const RENDER_STATE_DATA_IMAGE_ITERATOR: i32 = 22;
    pub const RENDER_STATE_IMAGE_DATA_IMAGE_ID: i32 = 2;
    pub const KITTY_IMAGE_DATA_WIDTH: i32 = 3;
    pub const KITTY_IMAGE_DATA_HEIGHT: i32 = 4;
    pub const KITTY_IMAGE_DATA_FORMAT: i32 = 5;
    pub const KITTY_IMAGE_DATA_PIXELS: i32 = 7;

    pub const SYS_OPT_DECODE_PNG: i32 = 2;

    #[repr(C)]
    pub struct SysImage {
        pub width: u32,
        pub height: u32,
        pub data: *mut u8,
        pub data_len: usize,
    }

    #[repr(C)]
    pub struct GhosttyString {
        pub ptr: *const u8,
        pub len: usize,
    }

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
        pub fn ghostty_terminal_get(terminal: Terminal, data: i32, out: *mut c_void) -> Result;
        pub fn ghostty_kitty_graphics_get(graphics: *mut c_void, data: i32, out: *mut c_void) -> Result;
        pub fn ghostty_kitty_graphics_placement_iterator_new(allocator: *const c_void, out: *mut *mut c_void) -> Result;
        pub fn ghostty_kitty_graphics_placement_iterator_free(iterator: *mut c_void);
        pub fn ghostty_kitty_graphics_placement_next(iterator: *mut c_void) -> bool;
        pub fn ghostty_kitty_graphics_placement_get(iterator: *mut c_void, data: i32, out: *mut c_void) -> Result;
        pub fn ghostty_kitty_graphics_image(graphics: *mut c_void, image_id: u32) -> *const c_void;
        pub fn ghostty_kitty_graphics_image_get(image: *const c_void, data: i32, out: *mut c_void) -> Result;
        pub fn ghostty_sys_set(option: i32, value: *const c_void) -> Result;
        pub fn ghostty_alloc(allocator: *const c_void, len: usize) -> *mut u8;
        pub fn ghostty_render_state_new(allocator: *const c_void, out: *mut *mut c_void) -> Result;
        pub fn ghostty_render_state_free(state: *mut c_void);
        pub fn ghostty_render_state_update(state: *mut c_void, terminal: Terminal) -> Result;
        pub fn ghostty_render_state_get(state: *mut c_void, data: i32, out: *mut c_void) -> Result;
        pub fn ghostty_render_state_image_iterator_new(allocator: *const c_void, out: *mut *mut c_void) -> Result;
        pub fn ghostty_render_state_image_iterator_free(iterator: *mut c_void);
        pub fn ghostty_render_state_image_iterator_next(iterator: *mut c_void) -> bool;
        pub fn ghostty_render_state_image_get(iterator: *mut c_void, data: i32, out: *mut c_void) -> Result;
        pub fn ghostty_kitty_graphics_placement_viewport_pos(
            iterator: *mut c_void,
            image: *const c_void,
            terminal: Terminal,
            out_col: *mut i32,
            out_row: *mut i32,
        ) -> Result;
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
/// One visible image lifted out of a phone snapshot (see
/// [`Terminal::lift_visible_images`]): straight RGBA, row-major.
pub struct ScreenImage {
    pub id: u32,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Content key of an image: width, height and straight RGBA. The phone caches
/// side images by it across sessions; the PNG decoder files originals by it.
pub fn rgba_hash(width: u32, height: u32, rgba: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(width.to_le_bytes());
    hasher.update(height.to_le_bytes());
    hasher.update(rgba);
    hex::encode(&hasher.finalize()[..16])
}

/// PNG files the decoder saw, by the hash of what they decoded to, newest
/// last: a side image can then travel as the program's own PNG when that
/// is smaller than a WebP of it.
static ORIGINALS: std::sync::Mutex<std::collections::VecDeque<(String, std::sync::Arc<Vec<u8>>)>> =
    std::sync::Mutex::new(std::collections::VecDeque::new());
const ORIGINALS_MAX_BYTES: usize = 32 << 20;

/// The PNG a program sent for these pixels, when the decoder still has it.
pub fn original_png(hash: &str) -> Option<std::sync::Arc<Vec<u8>>> {
    ORIGINALS.lock_or_recover().iter().rev().find(|(key, _)| key == hash).map(|(_, png)| png.clone())
}

fn remember_png(hash: String, png: &[u8]) {
    let mut originals = ORIGINALS.lock_or_recover();
    if originals.iter().any(|(key, _)| *key == hash) {
        return;
    }
    originals.push_back((hash, std::sync::Arc::new(png.to_vec())));
    let mut total: usize = originals.iter().map(|(_, png)| png.len()).sum();
    while total > ORIGINALS_MAX_BYTES {
        let Some((_, dropped)) = originals.pop_front() else { break };
        total -= dropped.len();
    }
}

/// Decodes a PNG to straight RGBA.
fn decode_png_rgba(png: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(png));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16 | png::Transformations::ALPHA);
    let mut reader = decoder.read_info().ok()?;
    let mut buffer = vec![0u8; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buffer).ok()?;
    buffer.truncate(info.buffer_size());
    let rgba = match info.color_type {
        png::ColorType::Rgba => buffer,
        png::ColorType::GrayscaleAlpha => buffer.as_chunks::<2>().0.iter().flat_map(|p| [p[0], p[0], p[0], p[1]]).collect(),
        png::ColorType::Rgb => buffer.as_chunks::<3>().0.iter().flat_map(|p| [p[0], p[1], p[2], 255]).collect(),
        png::ColorType::Grayscale => buffer.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        png::ColorType::Indexed => return None,
    };
    (rgba.len() == info.width as usize * info.height as usize * 4).then_some((info.width, info.height, rgba))
}

/// libghostty's PNG hook: without one, Kitty `f=100` images (the common
/// kind) never reached the mirror, so every cut lost them (measured).
#[cfg(has_ghostty)]
extern "C" fn decode_png_hook(
    _userdata: *mut c_void,
    allocator: *const c_void,
    data: *const u8,
    len: usize,
    out: *mut sys::SysImage,
) -> bool {
    let result = std::panic::catch_unwind(|| unsafe {
        let png = std::slice::from_raw_parts(data, len);
        let (width, height, rgba) = decode_png_rgba(png)?;
        let buffer = sys::ghostty_alloc(allocator, rgba.len());
        if buffer.is_null() {
            return None;
        }
        std::ptr::copy_nonoverlapping(rgba.as_ptr(), buffer, rgba.len());
        *out = sys::SysImage { width, height, data: buffer, data_len: rgba.len() };
        remember_png(rgba_hash(width, height, &rgba), png);
        Some(())
    });
    matches!(result, Ok(Some(())))
}

/// Installs the PNG hook once, before the first terminal exists.
fn install_png_decoder() {
    #[cfg(has_ghostty)]
    {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| unsafe {
            let hook: extern "C" fn(*mut c_void, *const c_void, *const u8, usize, *mut sys::SysImage) -> bool = decode_png_hook;
            sys::ghostty_sys_set(sys::SYS_OPT_DECODE_PNG, hook as *const c_void);
        });
    }
}

/// Kitty pixel formats (GhosttyKittyImageFormat) to straight RGBA.
fn to_rgba(raw: &[u8], format: i32, width: u32, height: u32) -> Option<Vec<u8>> {
    let pixels = width as usize * height as usize;
    let bpp = match format {
        0 => 3, // RGB
        1 => 4, // RGBA
        3 => 2, // gray + alpha
        4 => 1, // gray
        _ => return None,
    };
    if pixels == 0 || raw.len() != pixels * bpp {
        return None;
    }
    Some(match bpp {
        4 => raw.to_vec(),
        3 => raw.as_chunks::<3>().0.iter().flat_map(|p| [p[0], p[1], p[2], 255]).collect(),
        2 => raw.as_chunks::<2>().0.iter().flat_map(|p| [p[0], p[0], p[0], p[1]]).collect(),
        _ => raw.iter().flat_map(|&g| [g, g, g, 255]).collect(),
    })
}

/// A Kitty root-frame edit that turns image `id` into transparent zeros
/// (`X=1` overwrites: the default alpha-blends, and transparent over the
/// old pixels changed nothing; `o=z`: a zlib stream of zeros is ~13 bits
/// per 258 bytes).
pub fn blank_frame(id: u32, width: u32, height: u32) -> Vec<u8> {
    use base64::Engine;
    let data = base64::engine::general_purpose::STANDARD.encode(zlib_zeros(width as usize * height as usize * 4));
    let mut out = Vec::with_capacity(data.len() + 128);
    let chunks: Vec<&[u8]> = data.as_bytes().chunks(4096).collect();
    for (index, chunk) in chunks.iter().enumerate() {
        let more = u8::from(index + 1 < chunks.len());
        if index == 0 {
            out.extend_from_slice(format!("\x1b_Ga=f,r=1,X=1,f=32,o=z,s={width},v={height},i={id},q=2,m={more};").as_bytes());
        } else {
            out.extend_from_slice(format!("\x1b_Gm={more};").as_bytes());
        }
        out.extend_from_slice(chunk);
        out.extend_from_slice(b"\x1b\\");
    }
    out
}

/// A zlib stream of `n` zero bytes: one fixed-Huffman block, a literal zero
/// then length-258 copies at distance 1.
fn zlib_zeros(n: usize) -> Vec<u8> {
    struct Bits {
        out: Vec<u8>,
        acc: u32,
        len: u32,
    }
    impl Bits {
        fn put(&mut self, value: u32, count: u32) {
            self.acc |= value << self.len;
            self.len += count;
            while self.len >= 8 {
                self.out.push(self.acc as u8);
                self.acc >>= 8;
                self.len -= 8;
            }
        }
        // Huffman codes are packed most significant bit first.
        fn code(&mut self, code: u32, count: u32) {
            self.put(code.reverse_bits() >> (32 - count), count);
        }
    }
    let mut bits = Bits { out: vec![0x78, 0x01], acc: 0, len: 0 };
    bits.put(1, 1); // final block
    bits.put(1, 2); // fixed Huffman
    let mut left = n;
    if left > 0 {
        bits.code(0b0011_0000, 8); // literal 0
        left -= 1;
    }
    while left >= 258 {
        bits.code(0b1100_0101, 8); // length 258 (symbol 285)
        bits.code(0, 5); // distance 1
        left -= 258;
    }
    for _ in 0..left {
        bits.code(0b0011_0000, 8);
    }
    bits.code(0, 7); // end of block
    if bits.len > 0 {
        bits.out.push(bits.acc as u8);
    }
    let adler = (((n % 65_521) as u32) << 16) | 1;
    bits.out.extend_from_slice(&adler.to_be_bytes());
    bits.out
}

/// A snapshot cut for the phone, and the images lifted out of it.
pub struct PhoneCut {
    pub bytes: Vec<u8>,
    pub history_rows: usize,
    pub images: Vec<ScreenImage>,
}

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
        install_png_decoder();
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

    /// Drops every image not visible in the viewport, then caps what is left
    /// at `cap` bytes. Images placed only in scrollback are deleted with a
    /// Kitty delete command (only while the parser is at ground, so an
    /// unfinished sequence in the snapshot is never disturbed); images with
    /// no placement go to the storage limit, which evicts them first
    /// (measured). Visible means the renderer would draw it in the viewport
    /// (this covers virtual placements, shown through placeholder cells) or
    /// a direct placement overlaps the viewport. Returns the bytes kept.
    pub fn keep_visible_images(&mut self, cap: u64) -> u64 {
        #[cfg(has_ghostty)]
        unsafe {
            let mut graphics: *mut c_void = std::ptr::null_mut();
            if sys::ghostty_terminal_get(self.raw, sys::TERMINAL_DATA_KITTY_GRAPHICS, &mut graphics as *mut _ as *mut c_void) != sys::SUCCESS
                || graphics.is_null()
            {
                return 0;
            }
            let (placed, visible) = self.placed_and_visible(graphics);
            let mut ground = false;
            sys::ghostty_terminal_get(self.raw, sys::TERMINAL_DATA_VT_GROUND, &mut ground as *mut bool as *mut c_void);
            if ground {
                for id in placed.difference(&visible) {
                    self.write(format!("\x1b_Ga=d,d=I,i={id},q=2\x1b\\").as_bytes());
                }
                if sys::ghostty_terminal_get(self.raw, sys::TERMINAL_DATA_KITTY_GRAPHICS, &mut graphics as *mut _ as *mut c_void) != sys::SUCCESS
                    || graphics.is_null()
                {
                    return 0;
                }
            }
            let kept: u64 = visible
                .iter()
                .map(|&id| {
                    let image = sys::ghostty_kitty_graphics_image(graphics, id);
                    let mut len: usize = 0;
                    if !image.is_null() {
                        sys::ghostty_kitty_graphics_image_get(image, sys::KITTY_IMAGE_DATA_EXPECTED_LEN, &mut len as *mut usize as *mut c_void);
                    }
                    len as u64
                })
                .sum();
            // Never zero: zero disables Kitty graphics on the terminal.
            let limit = kept.min(cap).max(1);
            self.set_image_limit(limit);
            kept.min(cap)
        }
        #[cfg(not(has_ghostty))]
        {
            let _ = cap;
            0
        }
    }

    /// Image IDs with any placement, and those visible in the viewport: the
    /// renderer draws them (virtual placements included) or a direct
    /// placement overlaps the viewport.
    #[cfg(has_ghostty)]
    unsafe fn placed_and_visible(&self, graphics: *mut c_void) -> (std::collections::BTreeSet<u32>, std::collections::BTreeSet<u32>) {
        let mut placed = std::collections::BTreeSet::new();
        let mut visible: std::collections::BTreeSet<u32> = self.drawn_image_ids().into_iter().collect();
        let mut iterator: *mut c_void = std::ptr::null_mut();
        if sys::ghostty_kitty_graphics_placement_iterator_new(std::ptr::null(), &mut iterator) != sys::SUCCESS {
            return (placed, visible);
        }
        if sys::ghostty_kitty_graphics_get(graphics, sys::KITTY_DATA_PLACEMENT_ITERATOR, &mut iterator as *mut _ as *mut c_void) == sys::SUCCESS {
            while sys::ghostty_kitty_graphics_placement_next(iterator) {
                let mut id: u32 = 0;
                if sys::ghostty_kitty_graphics_placement_get(iterator, sys::KITTY_PLACEMENT_DATA_IMAGE_ID, &mut id as *mut u32 as *mut c_void) != sys::SUCCESS {
                    continue;
                }
                placed.insert(id);
                let image = sys::ghostty_kitty_graphics_image(graphics, id);
                let (mut col, mut row) = (0i32, 0i32);
                if !image.is_null() && sys::ghostty_kitty_graphics_placement_viewport_pos(iterator, image, self.raw, &mut col, &mut row) == sys::SUCCESS {
                    visible.insert(id);
                }
            }
        }
        sys::ghostty_kitty_graphics_placement_iterator_free(iterator);
        (placed, visible)
    }

    /// Takes the pixels of every visible image out of the terminal: each
    /// image keeps its id, size and placements, but its pixels become
    /// transparent zeros, which a snapshot stores in a few bytes once
    /// compressed. The phone puts the real pixels back with the same
    /// root-frame edit. A re-transmit would delete the placements (measured);
    /// a root-frame edit keeps them. Only at parser ground; images in a
    /// format without raw pixels (PNG the mirror could not decode) stay.
    pub fn lift_visible_images(&mut self) -> Vec<ScreenImage> {
        #[cfg(has_ghostty)]
        unsafe {
            let mut lifted = Vec::new();
            let mut ground = false;
            sys::ghostty_terminal_get(self.raw, sys::TERMINAL_DATA_VT_GROUND, &mut ground as *mut bool as *mut c_void);
            let mut graphics: *mut c_void = std::ptr::null_mut();
            if !ground
                || sys::ghostty_terminal_get(self.raw, sys::TERMINAL_DATA_KITTY_GRAPHICS, &mut graphics as *mut _ as *mut c_void) != sys::SUCCESS
                || graphics.is_null()
            {
                return lifted;
            }
            let (_, visible) = self.placed_and_visible(graphics);
            for id in visible {
                let image = sys::ghostty_kitty_graphics_image(graphics, id);
                if image.is_null() {
                    continue;
                }
                let (mut width, mut height, mut format) = (0u32, 0u32, -1i32);
                let mut pixels = sys::GhosttyString { ptr: std::ptr::null(), len: 0 };
                sys::ghostty_kitty_graphics_image_get(image, sys::KITTY_IMAGE_DATA_WIDTH, &mut width as *mut u32 as *mut c_void);
                sys::ghostty_kitty_graphics_image_get(image, sys::KITTY_IMAGE_DATA_HEIGHT, &mut height as *mut u32 as *mut c_void);
                sys::ghostty_kitty_graphics_image_get(image, sys::KITTY_IMAGE_DATA_FORMAT, &mut format as *mut i32 as *mut c_void);
                if sys::ghostty_kitty_graphics_image_get(image, sys::KITTY_IMAGE_DATA_PIXELS, &mut pixels as *mut _ as *mut c_void) != sys::SUCCESS
                    || pixels.ptr.is_null()
                {
                    continue;
                }
                let raw = std::slice::from_raw_parts(pixels.ptr, pixels.len);
                let Some(rgba) = to_rgba(raw, format, width, height) else { continue };
                lifted.push(ScreenImage { id, width, height, rgba });
            }
            for image in &lifted {
                self.write(&blank_frame(image.id, image.width, image.height));
            }
            lifted
        }
        #[cfg(not(has_ghostty))]
        Vec::new()
    }

    /// Image IDs the renderer draws in the viewport, virtual placements
    /// included (their placeholder cells are resolved by the render state).
    #[cfg(has_ghostty)]
    unsafe fn drawn_image_ids(&self) -> Vec<u32> {
        let mut ids = Vec::new();
        let mut state: *mut c_void = std::ptr::null_mut();
        if sys::ghostty_render_state_new(std::ptr::null(), &mut state) != sys::SUCCESS {
            return ids;
        }
        let mut iterator: *mut c_void = std::ptr::null_mut();
        if sys::ghostty_render_state_update(state, self.raw) == sys::SUCCESS
            && sys::ghostty_render_state_image_iterator_new(std::ptr::null(), &mut iterator) == sys::SUCCESS
        {
            if sys::ghostty_render_state_get(state, sys::RENDER_STATE_DATA_IMAGE_ITERATOR, &mut iterator as *mut _ as *mut c_void) == sys::SUCCESS {
                while sys::ghostty_render_state_image_iterator_next(iterator) {
                    let mut id: u32 = 0;
                    if sys::ghostty_render_state_image_get(iterator, sys::RENDER_STATE_IMAGE_DATA_IMAGE_ID, &mut id as *mut u32 as *mut c_void) == sys::SUCCESS {
                        ids.push(id);
                    }
                }
            }
            sys::ghostty_render_state_image_iterator_free(iterator);
        }
        sys::ghostty_render_state_free(state);
        ids
    }

    /// Primary scrollback rows, or `None` while the alternate screen is
    /// active (the getter reports the active screen).
    #[cfg(has_ghostty)]
    unsafe fn primary_history_rows(&self) -> Option<usize> {
        let mut screen: i32 = -1;
        sys::ghostty_terminal_get(self.raw, sys::TERMINAL_DATA_ACTIVE_SCREEN, &mut screen as *mut i32 as *mut c_void);
        if screen != sys::SCREEN_PRIMARY {
            return None;
        }
        let mut rows: usize = 0;
        (sys::ghostty_terminal_get(self.raw, sys::TERMINAL_DATA_SCROLLBACK_ROWS, &mut rows as *mut usize as *mut c_void) == sys::SUCCESS)
            .then_some(rows)
    }

    #[cfg(has_ghostty)]
    unsafe fn set_history_limit(&mut self, rows: usize) -> Result<(), GhosttyError> {
        let r = sys::ghostty_terminal_set(self.raw, sys::TERMINAL_OPT_SCROLLBACK_MAX_LINES, &rows as *const usize as *const c_void);
        if r != sys::SUCCESS {
            return Err(GhosttyError::Call("terminal_set(scrollback_max_lines)", r));
        }
        Ok(())
    }

    /// Kitty image storage limit for this terminal. Lowering it evicts
    /// images without placements first (measured), so a limit equal to the
    /// placed bytes drops exactly the unplaced ones.
    pub fn set_image_limit(&mut self, bytes: u64) {
        #[cfg(has_ghostty)]
        unsafe {
            sys::ghostty_terminal_set(self.raw, sys::TERMINAL_OPT_KITTY_IMAGE_STORAGE_LIMIT, &bytes as *const u64 as *const c_void);
        }
        #[cfg(not(has_ghostty))]
        let _ = bytes;
    }

    /// [Terminal::encode_for_phone] without image limits or lifting.
    #[cfg(test)]
    pub fn encode_trimmed(&self, min_history_rows: usize) -> Result<(Vec<u8>, usize), GhosttyError> {
        self.encode_for_phone(min_history_rows, u64::MAX, false).map(|cut| (cut.bytes, cut.history_rows))
    }

    /// A snapshot for the phone whose primary history keeps at least
    /// `min_history_rows` rows (all of them, when there are fewer) and less
    /// than a page more, with only the images visible in the viewport (up to
    /// `image_cap` bytes). With `lift_images`, those images keep their
    /// placements but travel beside the snapshot (see
    /// [Terminal::lift_visible_images]). The mirror itself is not modified.
    #[cfg(test)]
    pub fn encode_for_phone(&self, min_history_rows: usize, image_cap: u64, lift_images: bool) -> Result<PhoneCut, GhosttyError> {
        Self::cut_for_phone(&self.encode()?, min_history_rows, image_cap, lift_images)
    }

    /// [Terminal::encode_for_phone] from an already encoded snapshot: only the
    /// encode needs the mirror (and its lock); the cut works on copies.
    pub fn cut_for_phone(full: &[u8], min_history_rows: usize, image_cap: u64, lift_images: bool) -> Result<PhoneCut, GhosttyError> {
        #[cfg(has_ghostty)]
        unsafe {
            let target = min_history_rows.max(1);
            // The line limit keeps *at most* its rows, dropping complete
            // oldest pages. Find the smallest page-aligned count that still
            // holds `target`: peel pages one at a time off an image-free copy
            // (a getter per page, no encoding). The binary search this
            // replaces re-encoded the history per probe: 450 of a 700 ms cut
            // on a 17k-row OMP pane.
            let probe = Terminal::decode_with(full, Some(1))?;
            let limit = if probe.history_rows <= target {
                None
            } else {
                let mut text = probe.terminal;
                match text.primary_history_rows() {
                    // Alternate screen: nobody scrolls the primary history now.
                    None => Some(target),
                    Some(mut rows) => loop {
                        text.set_history_limit(rows - 1)?;
                        match text.primary_history_rows() {
                            Some(now) if now >= target && now < rows => rows = now,
                            _ => break Some(rows),
                        }
                    },
                }
            };
            let mut copy = Terminal::decode(full)?.terminal;
            if let Some(limit) = limit {
                copy.set_history_limit(limit)?;
            }
            copy.keep_visible_images(image_cap);
            let images = if lift_images { copy.lift_visible_images() } else { Vec::new() };
            let out = copy.encode()?;
            let kept = match copy.primary_history_rows() {
                Some(rows) => rows,
                None => Terminal::decode_with(&out, Some(1))?.history_rows,
            };
            Ok(PhoneCut { bytes: out, history_rows: kept, images })
        }
        #[cfg(not(has_ghostty))]
        {
            let _ = (full, min_history_rows, image_cap, lift_images);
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
        assert!((500..4970).contains(&kept), "rows {kept}");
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
        kitty_send(id, side, 't')
    }

    fn kitty_send(id: u32, side: u32, action: char) -> Vec<u8> {
        use base64::Engine;
        let pixels = vec![0x7fu8; (side * side * 4) as usize];
        let data = base64::engine::general_purpose::STANDARD.encode(pixels);
        let chunks: Vec<&[u8]> = data.as_bytes().chunks(4096).collect();
        let mut out = Vec::new();
        for (index, chunk) in chunks.iter().enumerate() {
            let more = if index + 1 < chunks.len() { 1 } else { 0 };
            let head = if index == 0 { format!("a={action},f=32,s={side},v={side},i={id},q=2,m={more}") } else { format!("m={more}") };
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

    #[test]
    fn a_phone_snapshot_carries_only_the_images_on_screen() {
        let bytes = fixture();
        let mut mirror = Terminal::decode_with(&bytes, Some(64 << 20)).unwrap().terminal;
        let image = 256 * 256 * 4;
        mirror.write(&kitty_send(1, 256, 'T'));
        mirror.write("\r\n".repeat(300).as_bytes()); // image 1 scrolls into history
        mirror.write(&kitty_image(2, 256)); // never placed
        mirror.write(&kitty_send(3, 256, 'T')); // on screen
        // Image 4: a virtual placement shown through a placeholder cell.
        let virtual_image = String::from_utf8(kitty_send(4, 256, 'T')).unwrap().replacen("a=T,", "a=T,U=1,", 1);
        mirror.write(virtual_image.as_bytes());
        mirror.write("\x1b[38;5;4m\u{10EEEE}\u{0305}\u{0305}\x1b[0m".as_bytes());
        let text = Terminal::decode(&bytes).unwrap().terminal.encode().unwrap().len();
        let out = mirror.encode_for_phone(1_000_000, 8 << 20, false).unwrap().bytes;
        let mut phone = Terminal::decode(&out).unwrap().terminal;
        assert_eq!(phone.keep_visible_images(u64::MAX), 2 * image, "the placed and the virtual image on screen survive");
        assert!((out.len() as u64) < text as u64 + 2 * image + image / 2, "history and unplaced images are gone: {} vs text {text}", out.len());
    }

    #[test]
    fn lifted_images_leave_their_placements_and_come_back_by_frame_edit() {
        use base64::Engine;
        let bytes = fixture();
        let mut mirror = Terminal::decode_with(&bytes, Some(64 << 20)).unwrap().terminal;
        mirror.write(&kitty_send(3, 256, 'T'));
        let cut = mirror.encode_for_phone(1_000_000, 8 << 20, true).unwrap();
        assert_eq!(cut.images.len(), 1);
        let lifted = &cut.images[0];
        assert_eq!((lifted.id, lifted.width, lifted.height), (3, 256, 256));
        assert!(lifted.rgba.iter().all(|&b| b == 0x7f), "the real pixels are lifted out");
        let packed = zstd::bulk::compress(&cut.bytes, 3).unwrap().len();
        assert!(packed < 16 << 10, "the blanked image costs nothing on the wire: {packed} B");

        let mut phone = Terminal::decode(&cut.bytes).unwrap().terminal;
        assert_eq!(unsafe { phone.drawn_image_ids() }, vec![3], "the placement survived the blanking");
        let blank = Terminal::decode(&cut.bytes).unwrap().terminal.encode_for_phone(1_000_000, 8 << 20, true).unwrap();
        assert!(blank.images[0].rgba.iter().all(|&b| b == 0), "the snapshot carries zeros");
        // The phone's fill: a root-frame edit with the real pixels.
        let data = base64::engine::general_purpose::STANDARD.encode(&lifted.rgba);
        let chunks: Vec<&[u8]> = data.as_bytes().chunks(4096).collect();
        for (index, chunk) in chunks.iter().enumerate() {
            let more = u8::from(index + 1 < chunks.len());
            let head = if index == 0 { format!("a=f,r=1,X=1,f=32,s=256,v=256,i=3,q=2,m={more}") } else { format!("m={more}") };
            phone.write(format!("\x1b_G{head};").as_bytes());
            phone.write(chunk);
            phone.write(b"\x1b\\");
        }
        let again = phone.encode_for_phone(1_000_000, 8 << 20, true).unwrap();
        assert!(again.images[0].rgba.iter().all(|&b| b == 0x7f), "the fill restored the pixels");
    }

    #[test]
    fn png_images_reach_the_mirror_and_keep_their_original() {
        use base64::Engine;
        let rgba: Vec<u8> = (0..16 * 16).flat_map(|i| [200, (i % 256) as u8, 10, 255]).collect();
        let mut png = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut png, 16, 16);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            encoder.write_header().unwrap().write_image_data(&rgba).unwrap();
        }
        let mut mirror = Terminal::decode_with(&fixture(), Some(64 << 20)).unwrap().terminal;
        let data = base64::engine::general_purpose::STANDARD.encode(&png);
        mirror.write(format!("\x1b_Ga=T,f=100,i=9,q=2;{data}\x1b\\").as_bytes());
        let cut = mirror.encode_for_phone(1_000_000, 8 << 20, true).unwrap();
        assert_eq!(cut.images.len(), 1, "a PNG image survives into the cut");
        assert_eq!(cut.images[0].rgba, rgba);
        assert_eq!(original_png(&rgba_hash(16, 16, &rgba)).as_deref(), Some(&png));
    }
}
