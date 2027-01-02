//! C ABI surface exposing the native Rust Matrix rain engine (`MatrixField`)
//! to thin OS screensaver wrappers (such as the macOS `Redpill.saver` Swift
//! `ScreenSaverView`).

use crate::cli::{BoldMode, ShimmerMode};
use crate::matrix::{Charset, Intensity, MatrixField, MatrixOptions};
use crate::theme::{MatrixColor, TerminalColors};
use crossterm::style::Color;
use std::ffi::{c_char, CStr};

/// Flat C-compatible cell emitted row-major (`rows * cols`) by the engine.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RedpillCell {
    /// Unicode scalar value (`' '` for blank or continuation cells).
    pub codepoint: u32,
    pub r: u8,
    pub g: u8,
    pub b: u8,
    /// Bit 0: bold, Bit 1: dim, Bit 2: continuation cell.
    pub flags: u8,
    pub _pad: u8,
}

pub const CELL_FLAG_BOLD: u8 = 1 << 0;
pub const CELL_FLAG_DIM: u8 = 1 << 1;
pub const CELL_FLAG_CONTINUATION: u8 = 1 << 2;

/// Color enum values shared across the C ABI.
pub const COLOR_GREEN: u8 = 0;
pub const COLOR_CYAN: u8 = 1;
pub const COLOR_MAGENTA: u8 = 2;
pub const COLOR_BLUE: u8 = 3;
pub const COLOR_RED: u8 = 4;
pub const COLOR_YELLOW: u8 = 5;
pub const COLOR_WHITE: u8 = 6;
pub const COLOR_RAINBOW: u8 = 7;

/// Configuration passed from the native screensaver host to the Rust engine.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RedpillConfig {
    /// Color index (`COLOR_GREEN` .. `COLOR_RAINBOW`).
    pub color: u8,
    /// Scroll speed `0..=10` (0 slowest, 10 fastest; default 7).
    pub speed: u8,
    /// 1 = dense full-width columns, 0 = classic spaced gutters.
    pub dense: u8,
    /// 1 = smooth phosphor tail fade, 0 = flat trail brightness.
    pub tail_fade: u8,
    /// 1 = speed-linked depth parallax, 0 = uniform brightness.
    pub depth: u8,
    /// 1 = fractional column speeds, 0 = classic 3-tier discrete speeds.
    pub fractional: u8,
    /// 1 = phosphor flash on glyph mutation, 0 = disabled.
    pub flash: u8,
    /// Canvas background RGB (for seamless phosphor tail fade).
    pub bg_r: u8,
    pub bg_g: u8,
    pub bg_b: u8,
}

impl Default for RedpillConfig {
    fn default() -> Self {
        Self {
            color: COLOR_GREEN,
            speed: 7,
            dense: 1,
            tail_fade: 1,
            depth: 1,
            fractional: 1,
            flash: 1,
            bg_r: 0,
            bg_g: 0,
            bg_b: 0,
        }
    }
}

/// Opaque handle owned by the native host.
pub struct RedpillEngine {
    field: MatrixField,
    cells: Vec<RedpillCell>,
}

fn color_from_code(code: u8) -> (MatrixColor, bool) {
    match code {
        COLOR_CYAN => (MatrixColor::Cyan, false),
        COLOR_MAGENTA => (MatrixColor::Magenta, false),
        COLOR_BLUE => (MatrixColor::Blue, false),
        COLOR_RED => (MatrixColor::Red, false),
        COLOR_YELLOW => (MatrixColor::Yellow, false),
        COLOR_WHITE => (MatrixColor::White, false),
        COLOR_RAINBOW => (MatrixColor::Green, true),
        _ => (MatrixColor::Green, false),
    }
}

fn decode_optional_message(ptr: *const c_char) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    // SAFETY: Caller passes either NULL or a valid NUL-terminated UTF-8 string.
    let cstr = unsafe { CStr::from_ptr(ptr) };
    let text = cstr.to_string_lossy().trim().to_string();
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

fn options_from_config(cfg: RedpillConfig, message: Option<String>) -> MatrixOptions {
    let (color, rainbow) = color_from_code(cfg.color);
    MatrixOptions {
        color,
        rainbow,
        bold: BoldMode::Occasional,
        charset: Charset::Japanese,
        async_scroll: true,
        fractional_speed: cfg.fractional != 0,
        fade: cfg.tail_fade != 0,
        depth: cfg.depth != 0,
        flash: cfg.flash != 0,
        dense: cfg.dense != 0,
        truecolor: true,
        terminal_colors: TerminalColors {
            bg: Some((cfg.bg_r, cfg.bg_g, cfg.bg_b)),
        },
        speed: cfg.speed.min(10),
        old_style: false,
        shimmer: ShimmerMode::Subtle,
        message,
    }
}

impl RedpillEngine {
    fn sync_cells(&mut self) {
        let src = self.field.cells();
        self.cells.resize(src.len(), RedpillCell::default());
        for (dst, cell) in self.cells.iter_mut().zip(src.iter()) {
            let (r, g, b) = match cell.fg {
                Some(Color::Rgb { r, g, b }) => (r, g, b),
                _ => (0, 0, 0),
            };
            let mut flags = 0u8;
            match cell.intensity {
                Intensity::Bold => flags |= CELL_FLAG_BOLD,
                Intensity::Dim => flags |= CELL_FLAG_DIM,
                Intensity::Normal => {}
            }
            if cell.continuation {
                flags |= CELL_FLAG_CONTINUATION;
            }
            *dst = RedpillCell {
                codepoint: cell.ch as u32,
                r,
                g,
                b,
                flags,
                _pad: 0,
            };
        }
    }
}

const VERSION_CSTR: &[u8] = concat!(env!("CARGO_PKG_VERSION"), "\0").as_bytes();

/// Return the NUL-terminated crate version string (e.g. `"0.4.1"`).
#[no_mangle]
pub extern "C" fn redpill_engine_version() -> *const c_char {
    VERSION_CSTR.as_ptr().cast::<c_char>()
}

/// Allocate and initialize a new Matrix engine for a `cols x rows` cell grid.
///
/// # Safety
/// `message_utf8` must be NULL or a valid NUL-terminated UTF-8 C string.
#[no_mangle]
pub unsafe extern "C" fn redpill_engine_new(
    cols: u16,
    rows: u16,
    cfg: RedpillConfig,
    message_utf8: *const c_char,
) -> *mut RedpillEngine {
    let opts = options_from_config(cfg, decode_optional_message(message_utf8));
    let mut field = MatrixField::new(cols.max(1), rows.max(1), opts);
    // Warm up a few frames so the screensaver opens with active rain immediately.
    for _ in 0..6 {
        field.step();
    }
    let mut engine = Box::new(RedpillEngine {
        field,
        cells: Vec::new(),
    });
    engine.sync_cells();
    Box::into_raw(engine)
}

/// Free an engine previously returned by [`redpill_engine_new`].
///
/// # Safety
/// `engine` must be NULL or a live pointer returned by [`redpill_engine_new`]
/// that has not already been freed.
#[no_mangle]
pub unsafe extern "C" fn redpill_engine_free(engine: *mut RedpillEngine) {
    if !engine.is_null() {
        drop(Box::from_raw(engine));
    }
}

/// Update live visual configuration without tearing down the engine.
///
/// # Safety
/// `engine` must be NULL or a live pointer returned by [`redpill_engine_new`].
/// `message_utf8` must be NULL or a valid NUL-terminated UTF-8 C string.
#[no_mangle]
pub unsafe extern "C" fn redpill_engine_configure(
    engine: *mut RedpillEngine,
    cfg: RedpillConfig,
    message_utf8: *const c_char,
) {
    let Some(engine) = engine.as_mut() else {
        return;
    };
    let (color, rainbow) = color_from_code(cfg.color);
    let want_dense = cfg.dense != 0;
    engine.field.opts.color = color;
    engine.field.opts.rainbow = rainbow;
    engine.field.opts.speed = cfg.speed.min(10);
    engine.field.opts.fade = cfg.tail_fade != 0;
    engine.field.opts.depth = cfg.depth != 0;
    engine.field.opts.fractional_speed = cfg.fractional != 0;
    engine.field.opts.flash = cfg.flash != 0;
    engine.field.opts.terminal_colors = TerminalColors {
        bg: Some((cfg.bg_r, cfg.bg_g, cfg.bg_b)),
    };
    engine.field.opts.message = decode_optional_message(message_utf8);
    if engine.field.opts.dense != want_dense {
        engine.field.toggle_dense();
    } else {
        engine.field.recompose();
    }
    engine.sync_cells();
}

/// Resize the cell grid (e.g. when the display or preview pane resizes).
///
/// # Safety
/// `engine` must be NULL or a live pointer returned by [`redpill_engine_new`].
#[no_mangle]
pub unsafe extern "C" fn redpill_engine_resize(engine: *mut RedpillEngine, cols: u16, rows: u16) {
    let Some(engine) = engine.as_mut() else {
        return;
    };
    let cols = cols.max(1);
    let rows = rows.max(1);
    let (cur_cols, cur_rows) = engine.field.dimensions();
    if cur_cols == usize::from(cols) && cur_rows == usize::from(rows) {
        return;
    }
    engine.field.resize(cols, rows);
    for _ in 0..4 {
        engine.field.step();
    }
    engine.sync_cells();
}

/// Advance the digital rain simulation by one frame.
///
/// # Safety
/// `engine` must be NULL or a live pointer returned by [`redpill_engine_new`].
#[no_mangle]
pub unsafe extern "C" fn redpill_engine_step(engine: *mut RedpillEngine) {
    let Some(engine) = engine.as_mut() else {
        return;
    };
    engine.field.step();
    engine.sync_cells();
}

/// Borrow the current row-major cell buffer (`rows * cols` elements).
///
/// The returned pointer remains valid until the next mutating call on `engine`.
///
/// # Safety
/// `engine` must be NULL or a live pointer returned by [`redpill_engine_new`].
/// `out_len` must be NULL or a valid writable pointer.
#[no_mangle]
pub unsafe extern "C" fn redpill_engine_cells(
    engine: *const RedpillEngine,
    out_len: *mut usize,
) -> *const RedpillCell {
    let Some(engine) = engine.as_ref() else {
        if !out_len.is_null() {
            *out_len = 0;
        }
        return std::ptr::null();
    };
    if !out_len.is_null() {
        *out_len = engine.cells.len();
    }
    engine.cells.as_ptr()
}

/// Return the recommended frame interval in milliseconds for the current speed.
///
/// # Safety
/// `engine` must be NULL or a live pointer returned by [`redpill_engine_new`].
#[no_mangle]
pub unsafe extern "C" fn redpill_engine_frame_interval_ms(engine: *const RedpillEngine) -> u32 {
    let Some(engine) = engine.as_ref() else {
        return 40;
    };
    engine.field.frame_interval().as_millis().clamp(10, 500) as u32
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;

    #[test]
    fn ffi_lifecycle_step_configure_resize_and_banner() {
        unsafe {
            let ver = CStr::from_ptr(redpill_engine_version())
                .to_str()
                .expect("valid version UTF-8");
            assert_eq!(ver, env!("CARGO_PKG_VERSION"));

            let msg = CString::new("Wake up, Neo").unwrap();
            let cfg = RedpillConfig::default();
            let engine = redpill_engine_new(40, 20, cfg, msg.as_ptr());
            assert!(!engine.is_null());

            let mut len = 0usize;
            let ptr = redpill_engine_cells(engine, &mut len);
            assert!(!ptr.is_null());
            assert_eq!(len, 40 * 20);

            for _ in 0..10 {
                redpill_engine_step(engine);
            }
            let cells = std::slice::from_raw_parts(ptr, len);
            assert!(
                cells.iter().any(|c| c.codepoint != ' ' as u32 && c.g > 0),
                "expected active green glyphs after stepping"
            );
            assert!(
                cells.iter().any(|c| c.codepoint == 'W' as u32),
                "expected centered banner text in cells"
            );

            // Switch to magenta + spaced + speed 9 and clear banner.
            let updated = RedpillConfig {
                color: COLOR_MAGENTA,
                speed: 9,
                dense: 0,
                ..cfg
            };
            redpill_engine_configure(engine, updated, std::ptr::null());
            assert!(redpill_engine_frame_interval_ms(engine) < 40);

            redpill_engine_resize(engine, 60, 25);
            let ptr2 = redpill_engine_cells(engine, &mut len);
            assert!(!ptr2.is_null());
            assert_eq!(len, 60 * 25);

            redpill_engine_free(engine);

            // Null safety checks.
            redpill_engine_step(std::ptr::null_mut());
            redpill_engine_resize(std::ptr::null_mut(), 10, 10);
            redpill_engine_configure(std::ptr::null_mut(), cfg, std::ptr::null());
            redpill_engine_free(std::ptr::null_mut());
            assert!(redpill_engine_cells(std::ptr::null(), &mut len).is_null());
            assert_eq!(len, 0);
        }
    }
}
