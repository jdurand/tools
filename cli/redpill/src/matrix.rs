//! Native Rust Matrix digital rain engine with multi-stream columns,
//! transparent terminal background, diff-buffered rendering, optional live
//! glyph mutation (`-k`), classic scrolling (`-o`), and centered banner (`-M`).

use crate::cli::{BoldMode, CharsetPreference, ShimmerMode};
use crate::theme::{has_japanese_font_support, MatrixColor, TerminalColors};
use crossterm::{
    cursor, queue,
    style::{Attribute, Color, Print, SetAttribute, SetForegroundColor},
    terminal::{Clear, ClearType},
};
use std::io::{self, Write};
use std::time::Duration;
use unicode_width::UnicodeWidthChar;

/// Half-width katakana (U+FF66..=U+FF9D) plus digits 0-9.
const JAPANESE_GLYPHS: &[char] = &[
    'ｦ', 'ｧ', 'ｨ', 'ｩ', 'ｪ', 'ｫ', 'ｬ', 'ｭ', 'ｮ', 'ｯ', 'ｰ', 'ｱ', 'ｲ', 'ｳ', 'ｴ', 'ｵ', 'ｶ', 'ｷ', 'ｸ',
    'ｹ', 'ｺ', 'ｻ', 'ｼ', 'ｽ', 'ｾ', 'ｿ', 'ﾀ', 'ﾁ', 'ﾂ', 'ﾃ', 'ﾄ', 'ﾅ', 'ﾆ', 'ﾇ', 'ﾈ', 'ﾉ', 'ﾊ', 'ﾋ',
    'ﾌ', 'ﾍ', 'ﾎ', 'ﾏ', 'ﾐ', 'ﾑ', 'ﾒ', 'ﾓ', 'ﾔ', 'ﾕ', 'ﾖ', 'ﾗ', 'ﾘ', 'ﾙ', 'ﾚ', 'ﾛ', 'ﾜ', 'ﾝ', '0',
    '1', '2', '3', '4', '5', '6', '7', '8', '9',
];

/// Sparse 1-cell structural symbols mixed lightly (~6%) into Japanese rain
/// to match the texture of the original Matrix glyph set without creating gaps.
const JAPANESE_SYMBOLS: &[char] = &[':', '=', '*', '+', '-', '<', '>', '¦'];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Charset {
    Japanese,
    Ascii,
    Lambda,
}

impl Charset {
    pub fn resolve(pref: CharsetPreference) -> Self {
        match pref {
            CharsetPreference::Japanese => Self::Japanese,
            CharsetPreference::Ascii => Self::Ascii,
            CharsetPreference::Lambda => Self::Lambda,
            CharsetPreference::Auto => {
                if has_japanese_font_support() {
                    Self::Japanese
                } else {
                    Self::Ascii
                }
            }
        }
    }

    pub fn random_char(self, rng: &mut fastrand::Rng) -> char {
        match self {
            Self::Japanese => {
                if rng.u8(0..16) == 0 {
                    JAPANESE_SYMBOLS[rng.usize(..JAPANESE_SYMBOLS.len())]
                } else {
                    JAPANESE_GLYPHS[rng.usize(..JAPANESE_GLYPHS.len())]
                }
            }
            Self::Ascii => rng.u8(33..=126) as char,
            Self::Lambda => 'λ',
        }
    }
}

/// Fixed-point denominator for column velocity (divisible by 1, 2, and 3 so
/// classic discrete async periods 1..=3 map cleanly alongside fractional speeds).
const VELOCITY_SCALE: u16 = 600;
const MIN_FRACTIONAL_VELOCITY: u16 = 150;
const DISCRETE_VELOCITIES: [u16; 3] = [600, 300, 200];
/// Number of global frame ticks a mutated glyph glows with phosphor re-excitation.
const FLASH_TICKS: u8 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Intensity {
    #[default]
    Normal,
    Bold,
    Dim,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Cell {
    pub ch: char,
    pub fg: Option<Color>,
    pub intensity: Intensity,
    /// Trailing half of a double-width character (must not be overwritten by `render_diff`).
    pub continuation: bool,
}

impl Cell {
    const BLANK: Self = Self {
        ch: ' ',
        fg: None,
        intensity: Intensity::Normal,
        continuation: false,
    };

    const CONTINUATION: Self = Self {
        ch: ' ',
        fg: None,
        intensity: Intensity::Normal,
        continuation: true,
    };
}

#[derive(Debug, Clone)]
struct Column {
    /// Target length of the stream currently entering at row 0.
    length: usize,
    /// Remaining glyphs to feed into the stream entering at row 0 before detaching.
    spawning_remaining: usize,
    /// Original length of the stream currently exiting the bottom row (if any),
    /// preserved independently of `length` when a new stream spawns above it.
    exiting_length: usize,
    /// Blank ticks to wait while row 0 is empty before starting the next stream.
    spaces: i32,
    /// Per-column advance velocity in `1..=VELOCITY_SCALE` (`VELOCITY_SCALE` = 1 row/tick).
    velocity: u16,
    /// Fixed-point accumulator; advances a row whenever `accum >= VELOCITY_SCALE`.
    accum: u16,
    /// Per-row glyph buffer (`None` = blank).
    glyphs: Vec<Option<char>>,
    /// Per-row white lead-head marker.
    heads: Vec<bool>,
    /// Per-row bold highlight bit (used in `BoldMode::Occasional`).
    bolds: Vec<bool>,
    /// Per-row remaining phosphor flash frames after glyph mutation.
    flashes: Vec<u8>,
    /// Per-row color for rainbow mode (`-r`).
    rainbow_colors: Vec<MatrixColor>,
    /// Old-style (`-o`) emitter state.
    old_emitting: bool,
    old_remaining: i32,
}

fn pick_velocity(async_scroll: bool, fractional_speed: bool, rng: &mut fastrand::Rng) -> u16 {
    if !async_scroll {
        VELOCITY_SCALE
    } else if fractional_speed {
        rng.u16(MIN_FRACTIONAL_VELOCITY..=VELOCITY_SCALE)
    } else {
        DISCRETE_VELOCITIES[rng.usize(..DISCRETE_VELOCITIES.len())]
    }
}

impl Column {
    fn new(
        rows: usize,
        rng: &mut fastrand::Rng,
        async_scroll: bool,
        fractional_speed: bool,
        dense: bool,
    ) -> Self {
        // Keep initial stagger within `0..rows` even in dense mode so slow
        // columns start populating within 1-2s; wider `rows * 2` gaps apply
        // between subsequent streams in `random_gap`.
        let max_space = max_gap_for(rows, false);
        let initial_space = rng.i32(0..max_space);
        let _ = dense;
        let length = random_stream_length(rows, rng);
        let velocity = pick_velocity(async_scroll, fractional_speed, rng);
        let accum = if async_scroll && fractional_speed {
            rng.u16(0..VELOCITY_SCALE)
        } else {
            0
        };
        Self {
            length,
            spawning_remaining: 0,
            exiting_length: 0,
            spaces: initial_space,
            velocity,
            accum,
            glyphs: vec![None; rows],
            heads: vec![false; rows],
            bolds: vec![false; rows],
            flashes: vec![0; rows],
            rainbow_colors: vec![MatrixColor::Green; rows],
            old_emitting: false,
            old_remaining: initial_space,
        }
    }

    fn resize(&mut self, rows: usize, rng: &mut fastrand::Rng) {
        self.glyphs.resize(rows, None);
        self.heads.resize(rows, false);
        self.bolds.resize(rows, false);
        self.flashes.resize(rows, 0);
        self.rainbow_colors.resize(rows, MatrixColor::Green);
        if self.length > rows {
            self.length = random_stream_length(rows, rng);
        }
        self.spawning_remaining = self.spawning_remaining.min(self.length);
        self.exiting_length = 0;
    }

    /// Normalized depth gain in `0.38..=1.0` based on column velocity:
    /// fast columns read as bright foreground, slow columns as dim background.
    fn depth_gain(&self, fractional_speed: bool) -> f32 {
        if !fractional_speed {
            return match self.velocity {
                600 => 1.0,
                300 => 0.69,
                _ => 0.38,
            };
        }
        let span = f32::from(VELOCITY_SCALE - MIN_FRACTIONAL_VELOCITY);
        let norm = (f32::from(self.velocity.saturating_sub(MIN_FRACTIONAL_VELOCITY)) / span)
            .clamp(0.0, 1.0);
        0.38 + 0.62 * norm
    }
}

fn random_stream_length(rows: usize, rng: &mut fastrand::Rng) -> usize {
    let min_len = 3.min(rows).max(1);
    let max_len = rows.saturating_sub(3).max(min_len);
    rng.usize(min_len..=max_len)
}

fn max_gap_for(rows: usize, dense: bool) -> i32 {
    let base = i32::try_from(rows).unwrap_or(i32::MAX);
    if dense { base.saturating_mul(2) } else { base }.max(2)
}

fn random_gap(rows: usize, dense: bool, rng: &mut fastrand::Rng) -> i32 {
    rng.i32(1..=max_gap_for(rows, dense))
}

fn random_rainbow_color(rng: &mut fastrand::Rng) -> MatrixColor {
    let palette = MatrixColor::RAINBOW;
    palette[rng.usize(..palette.len())]
}

/// Blend `fg` toward the terminal's background `bg` by `gain` (`0.0` = bg, `1.0` = fg),
/// with optional `head_mix` tinting toward bright white (dark bg) or deep black (light bg).
fn blend_rgb(
    bg: (u8, u8, u8),
    fg: (u8, u8, u8),
    gain: f32,
    head_mix: f32,
    light_bg: bool,
) -> Color {
    let g = gain.clamp(0.0, 1.0);
    let h = head_mix.clamp(0.0, 1.0);
    // Deepen bright neon foregrounds slightly on light backgrounds so mid-trails
    // stay crisp and legible instead of washing out against white.
    let fg_scale = if light_bg { 0.68 } else { 1.0 };
    let highlight = if light_bg { 0.0 } else { 255.0 };
    let mix = |bg_c: u8, fg_c: u8| -> u8 {
        let base = f32::from(fg_c) * fg_scale;
        let tinted = base * (1.0 - h) + highlight * h;
        let out = f32::from(bg_c) * (1.0 - g) + tinted * g;
        out.round().clamp(0.0, 255.0) as u8
    };
    Color::Rgb {
        r: mix(bg.0, fg.0),
        g: mix(bg.1, fg.1),
        b: mix(bg.2, fg.2),
    }
}

pub struct MatrixOptions {
    pub color: MatrixColor,
    pub rainbow: bool,
    pub bold: BoldMode,
    pub charset: Charset,
    pub async_scroll: bool,
    pub fractional_speed: bool,
    pub fade: bool,
    pub depth: bool,
    pub flash: bool,
    pub dense: bool,
    pub truecolor: bool,
    pub terminal_colors: TerminalColors,
    pub speed: u8,
    pub old_style: bool,
    pub shimmer: ShimmerMode,
    pub message: Option<String>,
}

pub struct MatrixField {
    cols: usize,
    rows: usize,
    /// Active rain streams (every column in dense mode, or even columns 0, 2, 4, ... when spaced).
    streams: Vec<Column>,
    /// Previous rendered frame (`rows * cols`) for minimal terminal diffing.
    prev: Vec<Cell>,
    /// Current composed frame (`rows * cols`).
    curr: Vec<Cell>,
    pub opts: MatrixOptions,
    pub paused: bool,
    rng: fastrand::Rng,
}

impl MatrixField {
    pub fn new(cols: u16, rows: u16, opts: MatrixOptions) -> Self {
        Self::with_seed(cols, rows, opts, fastrand::u64(..))
    }

    pub fn with_seed(cols: u16, rows: u16, opts: MatrixOptions, seed: u64) -> Self {
        let mut rng = fastrand::Rng::with_seed(seed);
        let cols = cols as usize;
        let rows = rows as usize;
        let stride = if opts.dense { 1 } else { 2 };
        let stream_count = cols.div_ceil(stride);
        let streams = (0..stream_count)
            .map(|_| {
                Column::new(
                    rows,
                    &mut rng,
                    opts.async_scroll,
                    opts.fractional_speed,
                    opts.dense,
                )
            })
            .collect();
        let size = cols.saturating_mul(rows);
        Self {
            cols,
            rows,
            streams,
            prev: vec![Cell::BLANK; size],
            curr: vec![Cell::BLANK; size],
            opts,
            paused: false,
            rng,
        }
    }

    pub fn cols(&self) -> usize {
        self.cols
    }

    pub fn rows(&self) -> usize {
        self.rows
    }

    pub fn frame_interval(&self) -> Duration {
        // Speed 0-10 where 0 is slowest (110ms) and 10 is fastest (10ms).
        // Default speed 7 maps to 40ms/frame.
        let clamped = self.opts.speed.min(10);
        let ms = u64::from(11 - clamped) * 10;
        Duration::from_millis(ms)
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        let cols = cols as usize;
        let rows = rows as usize;
        self.cols = cols;
        self.rows = rows;
        let stride = if self.opts.dense { 1 } else { 2 };
        let stream_count = cols.div_ceil(stride);
        for col in &mut self.streams {
            col.resize(rows, &mut self.rng);
        }
        while self.streams.len() < stream_count {
            self.streams.push(Column::new(
                rows,
                &mut self.rng,
                self.opts.async_scroll,
                self.opts.fractional_speed,
                self.opts.dense,
            ));
        }
        self.streams.truncate(stream_count);
        let size = cols.saturating_mul(rows);
        self.prev = vec![Cell::BLANK; size];
        self.curr = vec![Cell::BLANK; size];
        // Recompose immediately so paused frames and banners remain visible after resize.
        self.compose_frame();
    }

    pub fn toggle_dense(&mut self) {
        self.opts.dense = !self.opts.dense;
        let stride = if self.opts.dense { 1 } else { 2 };
        let stream_count = self.cols.div_ceil(stride);
        if self.opts.dense {
            // Spaced -> Dense: keep existing streams at even columns (0, 2, 4, ...)
            // and interleave fresh columns at odd positions (1, 3, 5, ...).
            let mut interleaved = Vec::with_capacity(stream_count);
            for col in self.streams.drain(..) {
                if interleaved.len() < stream_count {
                    interleaved.push(col);
                }
                if interleaved.len() < stream_count {
                    interleaved.push(Column::new(
                        self.rows,
                        &mut self.rng,
                        self.opts.async_scroll,
                        self.opts.fractional_speed,
                        true,
                    ));
                }
            }
            while interleaved.len() < stream_count {
                interleaved.push(Column::new(
                    self.rows,
                    &mut self.rng,
                    self.opts.async_scroll,
                    self.opts.fractional_speed,
                    true,
                ));
            }
            self.streams = interleaved;
        } else {
            // Dense -> Spaced: retain even-column streams at their exact screen positions.
            self.streams = self
                .streams
                .drain(..)
                .step_by(2)
                .take(stream_count)
                .collect();
        }
        self.compose_frame();
    }

    pub fn toggle_async(&mut self) {
        self.opts.async_scroll = !self.opts.async_scroll;
        for col in &mut self.streams {
            col.velocity = pick_velocity(
                self.opts.async_scroll,
                self.opts.fractional_speed,
                &mut self.rng,
            );
            col.accum = if self.opts.async_scroll && self.opts.fractional_speed {
                self.rng.u16(0..VELOCITY_SCALE)
            } else {
                0
            };
        }
    }

    /// Advance the digital rain simulation by one frame.
    pub fn step(&mut self) {
        if self.paused || self.rows == 0 || self.cols == 0 {
            return;
        }

        let rows = self.rows;
        let charset = self.opts.charset;
        let old_style = self.opts.old_style;
        let async_scroll = self.opts.async_scroll;
        let shimmer = self.opts.shimmer;
        let flash = self.opts.flash;
        let dense = self.opts.dense;

        for col in &mut self.streams {
            // Decay phosphor flash timers on every global frame tick so flashes stay
            // crisp (~120ms) even on slow background columns.
            for f in &mut col.flashes {
                *f = f.saturating_sub(1);
            }

            if async_scroll {
                col.accum = col.accum.saturating_add(col.velocity);
                if col.accum < VELOCITY_SCALE {
                    continue;
                }
                col.accum -= VELOCITY_SCALE;
            }

            if old_style {
                step_old_style(col, rows, charset, shimmer, flash, dense, &mut self.rng);
            } else {
                step_modern(col, rows, charset, shimmer, flash, dense, &mut self.rng);
            }
        }

        self.compose_frame();
    }

    /// Recompose the current frame without advancing the simulation (used when
    /// live visual options change while paused).
    pub fn recompose(&mut self) {
        self.compose_frame();
    }

    /// Return `(cols, rows)` of the active grid.
    pub fn dimensions(&self) -> (usize, usize) {
        (self.cols, self.rows)
    }

    fn compose_frame(&mut self) {
        self.curr.fill(Cell::BLANK);
        let rainbow = self.opts.rainbow;
        let bold_mode = self.opts.bold;
        let fade_enabled = self.opts.fade;
        let depth_enabled = self.opts.depth;
        let flash_enabled = self.opts.flash;
        let truecolor = self.opts.truecolor;
        let term_colors = self.opts.terminal_colors;
        let bg_rgb = term_colors.bg_rgb();
        let light_bg = term_colors.is_light_bg();
        let stride = if self.opts.dense { 1 } else { 2 };

        for (stream_idx, col) in self.streams.iter().enumerate() {
            let x = stream_idx * stride;
            if x >= self.cols {
                break;
            }

            let depth_gain = if depth_enabled {
                col.depth_gain(self.opts.fractional_speed)
            } else {
                1.0
            };

            // Walk contiguous runs so each glyph knows its normalized position along its trail.
            let mut y = 0;
            while y < self.rows {
                if col.glyphs[y].is_none() {
                    y += 1;
                    continue;
                }
                let top = y;
                while y + 1 < self.rows && col.glyphs[y + 1].is_some() {
                    y += 1;
                }
                let bottom = y;
                let run_len = bottom - top + 1;
                let spawning = top == 0 && col.spawning_remaining > 0;
                let exiting = bottom + 1 == self.rows && !col.heads[bottom];

                for row in top..=bottom {
                    let Some(ch) = col.glyphs[row] else {
                        continue;
                    };

                    // Normalized position in [0.0, 1.0]: 0.0 at oldest tail tip, 1.0 at newest head.
                    let fade_t = if !fade_enabled {
                        1.0
                    } else if spawning {
                        let denom = col.length.max(run_len).saturating_sub(1).max(1) as f32;
                        let dist_from_head = (bottom - row) as f32;
                        (1.0 - dist_from_head / denom).clamp(0.0, 1.0)
                    } else if exiting {
                        let target_len = col.exiting_length.max(run_len);
                        let denom = target_len.saturating_sub(1).max(1) as f32;
                        ((row - top) as f32 / denom).clamp(0.0, 1.0)
                    } else if run_len <= 1 {
                        1.0
                    } else {
                        (row - top) as f32 / (run_len - 1) as f32
                    };

                    let cell_color = if rainbow {
                        col.rainbow_colors[row]
                    } else {
                        self.opts.color
                    };
                    let flash_level = if flash_enabled {
                        f32::from(col.flashes[row]) / f32::from(FLASH_TICKS)
                    } else {
                        0.0
                    };

                    let (fg, intensity) = match (truecolor, term_colors.fg_rgb(cell_color)) {
                        (true, Some(rgb)) => shade_truecolor_cell(
                            bg_rgb,
                            light_bg,
                            rgb,
                            col.heads[row],
                            fade_enabled,
                            fade_t,
                            depth_gain,
                            flash_level,
                            bold_mode,
                            col.bolds[row],
                        ),
                        _ => shade_ansi_cell(
                            cell_color.to_crossterm(),
                            col.heads[row],
                            fade_enabled,
                            fade_t,
                            depth_gain,
                            flash_level,
                            bold_mode,
                            col.bolds[row],
                        ),
                    };

                    self.curr[row * self.cols + x] = Cell {
                        ch,
                        fg: Some(fg),
                        intensity,
                        continuation: false,
                    };
                }

                y += 1;
            }
        }

        // Optional `-M <message>` centered banner overlay.
        if let Some(msg) = self.opts.message.as_deref() {
            let banner_fg = if self.opts.rainbow {
                if self.opts.truecolor {
                    if light_bg {
                        Color::Rgb { r: 0, g: 0, b: 0 }
                    } else {
                        Color::Rgb {
                            r: 255,
                            g: 255,
                            b: 255,
                        }
                    }
                } else {
                    Color::White
                }
            } else if self.opts.truecolor {
                term_colors
                    .fg_rgb(self.opts.color)
                    .map(|(r, g, b)| Color::Rgb { r, g, b })
                    .unwrap_or_else(|| self.opts.color.to_crossterm())
            } else {
                self.opts.color.to_crossterm()
            };
            overlay_message(&mut self.curr, self.cols, self.rows, msg, banner_fg);
        }
    }

    /// Snapshot of the current composed grid (for tests).
    pub fn cells(&self) -> &[Cell] {
        &self.curr
    }

    /// Clear the screen and reset the diff buffer (called on startup and resize).
    pub fn full_clear<W: Write>(&mut self, out: &mut W) -> io::Result<()> {
        self.prev.fill(Cell::BLANK);
        queue!(out, SetAttribute(Attribute::Reset), Clear(ClearType::All))?;
        out.flush()
    }

    /// Render only cells that changed since the previous frame, keeping the
    /// terminal's default background untouched (transparent background).
    pub fn render_diff<W: Write>(&mut self, out: &mut W) -> io::Result<()> {
        let mut last_fg: Option<Color> = None;
        let mut last_intensity = Intensity::Normal;
        let mut need_reset = false;
        let mut any_written = false;

        for y in 0..self.rows {
            let row_offset = y * self.cols;
            for x in 0..self.cols {
                let idx = row_offset + x;
                let cell = self.curr[idx];
                if cell == self.prev[idx] {
                    continue;
                }
                self.prev[idx] = cell;
                if cell.continuation {
                    continue;
                }
                any_written = true;

                queue!(out, cursor::MoveTo(x as u16, y as u16))?;

                if cell.fg.is_none() {
                    if last_fg.is_some() || last_intensity != Intensity::Normal || need_reset {
                        queue!(out, SetAttribute(Attribute::Reset))?;
                        last_fg = None;
                        last_intensity = Intensity::Normal;
                        need_reset = false;
                    }
                    queue!(out, Print(' '))?;
                } else {
                    if cell.intensity != last_intensity {
                        if last_intensity != Intensity::Normal {
                            queue!(out, SetAttribute(Attribute::NormalIntensity))?;
                        }
                        match cell.intensity {
                            Intensity::Bold => queue!(out, SetAttribute(Attribute::Bold))?,
                            Intensity::Dim => queue!(out, SetAttribute(Attribute::Dim))?,
                            Intensity::Normal => {}
                        }
                        last_intensity = cell.intensity;
                    }
                    if cell.fg != last_fg {
                        if let Some(fg) = cell.fg {
                            queue!(out, SetForegroundColor(fg))?;
                        }
                        last_fg = cell.fg;
                    }
                    need_reset = true;
                    queue!(out, Print(cell.ch))?;
                }
            }
        }

        if any_written {
            if need_reset {
                queue!(out, SetAttribute(Attribute::Reset))?;
            }
            out.flush()?;
        }
        Ok(())
    }
}

#[allow(clippy::too_many_arguments)]
fn shade_truecolor_cell(
    bg_rgb: (u8, u8, u8),
    light_bg: bool,
    base_rgb: (u8, u8, u8),
    is_head: bool,
    fade_enabled: bool,
    fade_t: f32,
    depth_gain: f32,
    flash_level: f32,
    bold_mode: BoldMode,
    occasional_bold: bool,
) -> (Color, Intensity) {
    if is_head {
        let (head_gain, raw_mix, head_bold) = if depth_gain >= 0.78 {
            (1.0, 0.84, true)
        } else if depth_gain >= 0.56 {
            (0.86, 0.48, true)
        } else {
            (0.62, 0.14, false)
        };
        let head_mix = if light_bg { raw_mix * 0.85 } else { raw_mix };
        let intensity = match bold_mode {
            BoldMode::All => Intensity::Bold,
            BoldMode::None => Intensity::Normal,
            BoldMode::Occasional => {
                if head_bold {
                    Intensity::Bold
                } else {
                    Intensity::Normal
                }
            }
        };
        return (
            blend_rgb(bg_rgb, base_rgb, head_gain, head_mix, light_bg),
            intensity,
        );
    }

    let trail_gain = if fade_enabled {
        0.04 + 0.96 * fade_t.powf(1.5)
    } else {
        1.0
    };
    let depth_flash = flash_level * depth_gain;
    let gain = (trail_gain * depth_gain + 0.35 * depth_flash).clamp(0.03, 1.0);
    let flash_mix = 0.38 * depth_flash;
    let fg = blend_rgb(bg_rgb, base_rgb, gain, flash_mix, light_bg);

    let intensity = match bold_mode {
        BoldMode::All => Intensity::Bold,
        BoldMode::None => Intensity::Normal,
        BoldMode::Occasional => {
            if (flash_level >= 0.5 && depth_gain >= 0.56)
                || (occasional_bold && trail_gain >= 0.55 && depth_gain >= 0.65)
            {
                Intensity::Bold
            } else {
                Intensity::Normal
            }
        }
    };
    (fg, intensity)
}

#[allow(clippy::too_many_arguments)]
fn shade_ansi_cell(
    body_color: Color,
    is_head: bool,
    fade_enabled: bool,
    fade_t: f32,
    depth_gain: f32,
    flash_level: f32,
    bold_mode: BoldMode,
    occasional_bold: bool,
) -> (Color, Intensity) {
    if is_head {
        if depth_gain < 0.56 && !matches!(bold_mode, BoldMode::All) {
            return (body_color, Intensity::Normal);
        }
        let intensity = if matches!(bold_mode, BoldMode::None) {
            Intensity::Normal
        } else {
            Intensity::Bold
        };
        return (Color::White, intensity);
    }

    if flash_level > 0.0 {
        let intensity = match bold_mode {
            BoldMode::All => Intensity::Bold,
            BoldMode::None => Intensity::Normal,
            BoldMode::Occasional => {
                if depth_gain < 0.56 {
                    // Lift Dim background trails to Normal without exceeding their Normal head.
                    Intensity::Normal
                } else {
                    Intensity::Bold
                }
            }
        };
        return (body_color, intensity);
    }

    let is_dim = (fade_enabled && fade_t < 0.38) || depth_gain < 0.56;
    let intensity = match bold_mode {
        BoldMode::All => Intensity::Bold,
        BoldMode::None => {
            if is_dim {
                Intensity::Dim
            } else {
                Intensity::Normal
            }
        }
        BoldMode::Occasional => {
            if is_dim {
                Intensity::Dim
            } else if occasional_bold || (fade_enabled && fade_t >= 0.85 && depth_gain >= 0.78) {
                Intensity::Bold
            } else {
                Intensity::Normal
            }
        }
    };
    (body_color, intensity)
}

fn overlay_message(curr: &mut [Cell], cols: usize, rows: usize, msg: &str, fg: Color) {
    if rows < 3 || cols < 4 {
        return;
    }
    let max_width = cols.saturating_sub(2);
    // Lay out display-width-aware printable glyphs, truncating cleanly before a
    // wide glyph would overflow `max_width` and ignoring zero-width combining chars.
    let mut glyphs: Vec<(char, usize)> = Vec::new();
    let mut total_width = 0usize;
    for ch in msg.chars() {
        let w = ch.width().unwrap_or(0);
        if w == 0 {
            continue;
        }
        if total_width + w > max_width {
            break;
        }
        glyphs.push((ch, w));
        total_width += w;
    }
    if total_width == 0 {
        return;
    }

    let cy = rows / 2;
    let cx = cols.saturating_sub(total_width) / 2;

    // Clear a 1-row / 2-col padding border around the banner so text is crisp.
    let y_start = cy.saturating_sub(1);
    let y_end = (cy + 1).min(rows - 1);
    let x_start = cx.saturating_sub(2);
    let x_end = (cx + total_width + 2).min(cols);
    for y in y_start..=y_end {
        for x in x_start..x_end {
            curr[y * cols + x] = Cell::BLANK;
        }
    }

    let mut cursor_x = cx;
    for (ch, w) in glyphs {
        curr[cy * cols + cursor_x] = Cell {
            ch,
            fg: Some(fg),
            intensity: Intensity::Bold,
            continuation: false,
        };
        for offset in 1..w {
            if cursor_x + offset < cols {
                curr[cy * cols + cursor_x + offset] = Cell::CONTINUATION;
            }
        }
        cursor_x += w;
    }
}

/// Advances all active streams in a column by one tick.
/// Multiple streams can cascade down the same column simultaneously: each
/// contiguous run extends by 1 row at its bottom (with a glowing white head)
/// and erases 1 row at its top once detached, while a new stream spawns at
/// row 0 once the inter-stream gap reaches zero.
fn step_modern(
    col: &mut Column,
    rows: usize,
    charset: Charset,
    shimmer: ShimmerMode,
    flash: bool,
    dense: bool,
    rng: &mut fastrand::Rng,
) {
    // 1. Collect contiguous active runs (top..=bottom) from top to bottom.
    let mut runs: Vec<(usize, usize)> = Vec::new();
    let mut y = 0;
    while y < rows {
        if col.glyphs[y].is_some() {
            let top = y;
            while y + 1 < rows && col.glyphs[y + 1].is_some() {
                y += 1;
            }
            runs.push((top, y));
        }
        y += 1;
    }

    // 2. Advance each run bottom-to-top so extending `bottom + 1` never collides
    //    with a lower run's old `top` (which already shifted down).
    for &(top, bottom) in runs.iter().rev() {
        let was_head = col.heads[bottom];
        col.heads[bottom] = false;

        // Extend stream head by one row downward, or record its original length
        // as it begins exiting off the bottom edge.
        if bottom + 1 < rows {
            let next_y = bottom + 1;
            col.glyphs[next_y] = Some(charset.random_char(rng));
            col.heads[next_y] = true;
            col.bolds[next_y] = rng.u8(0..4) == 0;
            col.flashes[next_y] = 0;
            col.rainbow_colors[next_y] = random_rainbow_color(rng);
        } else if was_head {
            let run_len = bottom - top + 1;
            col.exiting_length = if top == 0 {
                run_len + col.spawning_remaining
            } else {
                run_len
            };
        }

        // Shimmer: periodically mutate characters inside the falling trail, optionally
        // triggering a brief phosphor flash on the mutated cell.
        let mutate_period = match shimmer {
            ShimmerMode::Subtle => Some(24),
            ShimmerMode::Intense => Some(8),
            ShimmerMode::Off => None,
        };
        if let Some(period) = mutate_period {
            for row in top..=bottom {
                if rng.u8(0..period) == 0 {
                    let prev = col.glyphs[row];
                    let next = charset.random_char(rng);
                    col.glyphs[row] = Some(next);
                    if flash && prev != Some(next) {
                        col.flashes[row] = FLASH_TICKS;
                    }
                }
            }
        }

        // Either keep growing from row 0 until target length is reached, or
        // advance the tail by erasing `top`.
        if top == 0 && col.spawning_remaining > 0 {
            col.spawning_remaining -= 1;
            if col.spawning_remaining == 0 {
                col.spaces = random_gap(rows, dense, rng);
            }
        } else {
            col.glyphs[top] = None;
            col.heads[top] = false;
            col.bolds[top] = false;
            col.flashes[top] = 0;
        }
    }

    if col.glyphs[rows - 1].is_none() {
        col.exiting_length = 0;
    }

    // 3. If row 0 is blank, either count down the gap or spawn a new stream
    //    (even while earlier streams are still falling lower in this column).
    if col.glyphs[0].is_none() {
        if col.spaces > 0 {
            col.spaces -= 1;
        } else {
            col.length = random_stream_length(rows, rng);
            col.glyphs[0] = Some(charset.random_char(rng));
            col.heads[0] = true;
            col.bolds[0] = rng.u8(0..4) == 0;
            col.flashes[0] = 0;
            col.rainbow_colors[0] = random_rainbow_color(rng);
            col.spawning_remaining = col.length.saturating_sub(1);
            if col.spawning_remaining == 0 {
                col.spaces = random_gap(rows, dense, rng);
            }
        }
    }
}

fn step_old_style(
    col: &mut Column,
    rows: usize,
    charset: Charset,
    shimmer: ShimmerMode,
    flash: bool,
    dense: bool,
    rng: &mut fastrand::Rng,
) {
    if rows == 0 {
        return;
    }
    let prev_last_blank = col.glyphs[rows - 1].is_none();

    // Shift column downward by one row.
    for y in (1..rows).rev() {
        col.glyphs[y] = col.glyphs[y - 1];
        col.bolds[y] = col.bolds[y - 1];
        col.flashes[y] = col.flashes[y - 1];
        col.rainbow_colors[y] = col.rainbow_colors[y - 1];
    }

    if col.old_remaining <= 0 {
        col.old_emitting = !col.old_emitting;
        if col.old_emitting {
            let len = random_stream_length(rows, rng);
            col.length = len;
            col.old_remaining = len as i32;
        } else {
            col.old_remaining = random_gap(rows, dense, rng);
        }
    }

    col.old_remaining -= 1;
    if col.old_emitting {
        col.spawning_remaining = col.old_remaining.max(0) as usize;
        col.glyphs[0] = Some(charset.random_char(rng));
        col.bolds[0] = rng.u8(0..4) == 0;
        col.flashes[0] = 0;
        col.rainbow_colors[0] = random_rainbow_color(rng);
    } else {
        col.spawning_remaining = 0;
        col.glyphs[0] = None;
        col.bolds[0] = false;
        col.flashes[0] = 0;
    }

    if col.glyphs[rows - 1].is_none() {
        col.exiting_length = 0;
    } else if prev_last_blank {
        let mut top = rows - 1;
        while top > 0 && col.glyphs[top - 1].is_some() {
            top -= 1;
        }
        let run_len = rows - top;
        col.exiting_length = if top == 0 {
            run_len + col.spawning_remaining
        } else {
            run_len
        };
    }

    // In old-style mode, highlight the bottom-most cell of each contiguous run.
    for y in 0..rows {
        col.heads[y] = col.glyphs[y].is_some() && (y + 1 < rows && col.glyphs[y + 1].is_none());
    }

    // Apply shimmer mutation to trailing cells in old-style mode, skipping
    // newly emitted row-0 cells and lead heads.
    let mutate_period = match shimmer {
        ShimmerMode::Subtle => Some(24),
        ShimmerMode::Intense => Some(8),
        ShimmerMode::Off => None,
    };
    if let Some(period) = mutate_period {
        let start_row = usize::from(col.old_emitting);
        for y in start_row..rows {
            if col.glyphs[y].is_some() && !col.heads[y] && rng.u8(0..period) == 0 {
                let prev = col.glyphs[y];
                let next = charset.random_char(rng);
                col.glyphs[y] = Some(next);
                if flash && prev != Some(next) {
                    col.flashes[y] = FLASH_TICKS;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_opts() -> MatrixOptions {
        MatrixOptions {
            color: MatrixColor::Green,
            rainbow: false,
            bold: BoldMode::Occasional,
            charset: Charset::Japanese,
            async_scroll: false,
            fractional_speed: true,
            fade: true,
            depth: true,
            flash: true,
            dense: true,
            truecolor: true,
            terminal_colors: TerminalColors::default(),
            speed: 7,
            old_style: false,
            shimmer: ShimmerMode::Subtle,
            message: None,
        }
    }

    #[test]
    fn simulation_populates_japanese_rain_and_renders_diffs() {
        let mut field = MatrixField::with_seed(40, 20, test_opts(), 42);
        for _ in 0..30 {
            field.step();
        }
        let active: Vec<&Cell> = field.cells().iter().filter(|c| c.fg.is_some()).collect();
        assert!(!active.is_empty(), "expected active rain cells");
        for cell in &active {
            assert!(
                JAPANESE_GLYPHS.contains(&cell.ch) || JAPANESE_SYMBOLS.contains(&cell.ch),
                "unexpected glyph outside Japanese Matrix set: {:?}",
                cell.ch
            );
        }

        let mut buf = Vec::new();
        field.render_diff(&mut buf).unwrap();
        assert!(!buf.is_empty(), "first render should emit ANSI sequences");

        // Second render without stepping must emit zero bytes (diff buffer).
        buf.clear();
        field.render_diff(&mut buf).unwrap();
        assert!(buf.is_empty(), "unchanged frame should emit nothing");
    }

    #[test]
    fn tall_column_supports_multiple_simultaneous_streams() {
        let mut field = MatrixField::with_seed(40, 50, test_opts(), 123);
        let mut saw_multi_stream_col = false;
        for _ in 0..120 {
            field.step();
            for col in &field.streams {
                let heads = col.heads.iter().filter(|&&h| h).count();
                if heads >= 2 {
                    saw_multi_stream_col = true;
                    break;
                }
            }
            if saw_multi_stream_col {
                break;
            }
        }
        assert!(
            saw_multi_stream_col,
            "expected at least one tall column to host multiple simultaneous streams"
        );
    }

    #[test]
    fn message_overlay_renders_centered_banner_and_wide_cjk_cells() {
        let mut opts = test_opts();
        opts.message = Some("Wake up, Neo".into());
        let mut field = MatrixField::with_seed(40, 15, opts, 5);
        field.step();
        let cy = 15 / 2;
        let row_text: String = (0..40).map(|x| field.cells()[cy * 40 + x].ch).collect();
        assert!(row_text.contains("Wake up, Neo"), "row was: {row_text:?}");

        // Wide CJK banner reserves continuation cells so glyphs never overlap.
        let mut cjk_opts = test_opts();
        cjk_opts.message = Some("日本語".into());
        let mut cjk = MatrixField::with_seed(20, 9, cjk_opts, 5);
        cjk.step();
        let row = &cjk.cells()[(9 / 2) * 20..(9 / 2 + 1) * 20];
        let pos = row.iter().position(|c| c.ch == '日').unwrap();
        assert!(row[pos + 1].continuation);
        assert_eq!(row[pos + 2].ch, '本');
        assert!(row[pos + 3].continuation);
        assert_eq!(row[pos + 4].ch, '語');
        assert!(row[pos + 5].continuation);

        // Resizing while paused immediately recomposes the banner.
        cjk.paused = true;
        cjk.resize(30, 11);
        let resized_row = &cjk.cells()[(11 / 2) * 30..(11 / 2 + 1) * 30];
        assert!(resized_row.iter().any(|c| c.ch == '日'));
    }

    #[test]
    fn lambda_mode_only_emits_lambda() {
        let mut opts = test_opts();
        opts.charset = Charset::Lambda;
        opts.bold = BoldMode::All;
        let mut field = MatrixField::with_seed(20, 12, opts, 7);
        for _ in 0..25 {
            field.step();
        }
        let active: Vec<&Cell> = field.cells().iter().filter(|c| c.fg.is_some()).collect();
        assert!(!active.is_empty());
        assert!(active
            .iter()
            .all(|c| c.ch == 'λ' && c.intensity == Intensity::Bold));
    }

    #[test]
    fn old_style_changes_and_resize_do_not_panic() {
        let mut opts = test_opts();
        opts.old_style = true;
        opts.rainbow = true;
        opts.async_scroll = true;
        opts.shimmer = ShimmerMode::Intense;
        let mut field = MatrixField::with_seed(30, 15, opts, 99);
        for _ in 0..40 {
            field.step();
        }
        field.opts.old_style = false;
        field.resize(10, 5);
        for _ in 0..20 {
            field.step();
        }
        field.resize(60, 25);
        for _ in 0..20 {
            field.step();
        }
        assert_eq!(field.cells().len(), 60 * 25);
    }

    #[test]
    fn async_scroll_assigns_varying_column_speeds_and_toggles_cleanly() {
        let mut opts = test_opts();
        opts.async_scroll = true;
        opts.fractional_speed = true;
        let mut field = MatrixField::with_seed(60, 20, opts, 17);
        let velocities: Vec<u16> = field.streams.iter().map(|c| c.velocity).collect();
        assert!(velocities
            .iter()
            .all(|&v| (MIN_FRACTIONAL_VELOCITY..=VELOCITY_SCALE).contains(&v)));
        let distinct: std::collections::HashSet<u16> = velocities.iter().copied().collect();
        assert!(
            distinct.len() > 10,
            "expected many distinct fractional velocities, got {}",
            distinct.len()
        );

        field.toggle_async();
        assert!(!field.opts.async_scroll);
        assert!(field.streams.iter().all(|c| c.velocity == VELOCITY_SCALE));
        assert!(field.streams.iter().all(|c| c.accum == 0));

        // Round-trip back to async restores fractional velocities.
        field.toggle_async();
        assert!(field.opts.async_scroll);
        assert!(field
            .streams
            .iter()
            .all(|c| (MIN_FRACTIONAL_VELOCITY..=VELOCITY_SCALE).contains(&c.velocity)));

        let mut disc_opts = test_opts();
        disc_opts.async_scroll = true;
        disc_opts.fractional_speed = false;
        let mut disc = MatrixField::with_seed(60, 20, disc_opts, 17);
        let disc_v: Vec<u16> = disc.streams.iter().map(|c| c.velocity).collect();
        assert!(disc_v.iter().all(|v| DISCRETE_VELOCITIES.contains(v)));
        assert!(DISCRETE_VELOCITIES.iter().all(|v| disc_v.contains(v)));
        assert!(disc.streams.iter().all(|c| c.accum == 0));

        // Widening resize in discrete mode preserves the 3 discrete tiers.
        disc.resize(80, 20);
        assert!(disc
            .streams
            .iter()
            .all(|c| DISCRETE_VELOCITIES.contains(&c.velocity)));

        // Discrete depth_gain preserves exact 3-tier values; fractional interpolates smoothly.
        let mut col = Column::new(10, &mut fastrand::Rng::with_seed(1), true, false, true);
        col.velocity = 600;
        assert!((col.depth_gain(false) - 1.0).abs() < 1e-6);
        col.velocity = 300;
        assert!((col.depth_gain(false) - 0.69).abs() < 1e-6);
        col.velocity = 200;
        assert!((col.depth_gain(false) - 0.38).abs() < 1e-6);
        col.velocity = 150;
        assert!((col.depth_gain(true) - 0.38).abs() < 1e-6);
        col.velocity = 375;
        assert!((col.depth_gain(true) - 0.69).abs() < 1e-6);
        col.velocity = 600;
        assert!((col.depth_gain(true) - 1.0).abs() < 1e-6);

        // Verify fixed-point accumulator step cadence over 12 ticks.
        for (vel, expected_steps) in [(600, 12), (450, 9), (300, 6), (200, 4), (150, 3)] {
            let mut accum = 0u16;
            let mut steps = 0usize;
            for _ in 0..12 {
                accum = accum.saturating_add(vel);
                if accum >= VELOCITY_SCALE {
                    accum -= VELOCITY_SCALE;
                    steps += 1;
                }
            }
            assert_eq!(
                steps, expected_steps,
                "unexpected cadence for velocity {vel}"
            );
        }
    }

    #[test]
    fn tail_fade_scales_brightness_and_respects_no_fade() {
        fn luma(c: Color) -> u16 {
            match c {
                Color::Rgb { r, g, b } => u16::from(r) + u16::from(g) + u16::from(b),
                other => panic!("expected Color::Rgb, got {other:?}"),
            }
        }

        let (head, _) = shade_truecolor_cell(
            (0, 0, 0),
            false,
            (0, 255, 70),
            true,
            true,
            1.0,
            1.0,
            0.0,
            BoldMode::Occasional,
            false,
        );
        let (near_head, _) = shade_truecolor_cell(
            (0, 0, 0),
            false,
            (0, 255, 70),
            false,
            true,
            0.9,
            1.0,
            0.0,
            BoldMode::Occasional,
            false,
        );
        let (tail, _) = shade_truecolor_cell(
            (0, 0, 0),
            false,
            (0, 255, 70),
            false,
            true,
            0.05,
            1.0,
            0.0,
            BoldMode::Occasional,
            false,
        );
        assert!(luma(head) > luma(near_head));
        assert!(luma(near_head) > luma(tail));

        // Background-aware fade blends tails toward the terminal's actual background RGB.
        let bg = (30u8, 30u8, 46u8);
        let (bg_tail, _) = shade_truecolor_cell(
            bg,
            false,
            (0, 255, 70),
            false,
            true,
            0.0,
            1.0,
            0.0,
            BoldMode::Occasional,
            false,
        );
        let Color::Rgb { r, g, b } = bg_tail else {
            panic!("expected Color::Rgb");
        };
        assert!((i16::from(r) - i16::from(bg.0)).abs() <= 3);
        assert!((i16::from(g) - i16::from(bg.1)).abs() <= 12);
        assert!((i16::from(b) - i16::from(bg.2)).abs() <= 3);

        // Light terminal backgrounds fade tails upward toward the light background.
        let light_bg = (240u8, 240u8, 245u8);
        let (light_tail, _) = shade_truecolor_cell(
            light_bg,
            true,
            (0, 140, 50),
            false,
            true,
            0.0,
            1.0,
            0.0,
            BoldMode::Occasional,
            false,
        );
        let (light_head, _) = shade_truecolor_cell(
            light_bg,
            true,
            (0, 140, 50),
            true,
            true,
            1.0,
            1.0,
            0.0,
            BoldMode::Occasional,
            false,
        );
        assert!(luma(light_tail) > luma(light_head));

        let (flat_near, _) = shade_truecolor_cell(
            (0, 0, 0),
            false,
            (0, 255, 70),
            false,
            false,
            0.9,
            1.0,
            0.0,
            BoldMode::Occasional,
            false,
        );
        let (flat_tail, _) = shade_truecolor_cell(
            (0, 0, 0),
            false,
            (0, 255, 70),
            false,
            false,
            0.05,
            1.0,
            0.0,
            BoldMode::Occasional,
            false,
        );
        assert_eq!(flat_near, flat_tail);

        // ANSI fallback dims trailing glyphs and bolds upper glyphs.
        let (_, ansi_tail) = shade_ansi_cell(
            Color::Green,
            false,
            true,
            0.1,
            1.0,
            0.0,
            BoldMode::Occasional,
            false,
        );
        let (_, ansi_near) = shade_ansi_cell(
            Color::Green,
            false,
            true,
            0.9,
            1.0,
            0.0,
            BoldMode::Occasional,
            false,
        );
        assert_eq!(ansi_tail, Intensity::Dim);
        assert_eq!(ansi_near, Intensity::Bold);
    }

    #[test]
    fn render_diff_resets_intensity_between_bold_and_dim() {
        let mut opts = test_opts();
        opts.truecolor = false;
        let mut field = MatrixField::with_seed(4, 2, opts, 1);
        field.curr[0] = Cell {
            ch: 'A',
            fg: Some(Color::Green),
            intensity: Intensity::Bold,
            continuation: false,
        };
        field.curr[1] = Cell {
            ch: 'B',
            fg: Some(Color::Green),
            intensity: Intensity::Dim,
            continuation: false,
        };
        field.curr[2] = Cell {
            ch: 'C',
            fg: Some(Color::Green),
            intensity: Intensity::Normal,
            continuation: false,
        };
        let mut buf = Vec::new();
        field.render_diff(&mut buf).unwrap();
        let rendered = String::from_utf8(buf).unwrap();
        assert!(
            rendered.contains("\x1b[22m\x1b[2m"),
            "expected NormalIntensity before Dim transition, got {rendered:?}"
        );
    }

    #[test]
    fn old_style_and_multi_stream_exit_preserve_monotonic_fade() {
        fn luma(c: Color) -> u16 {
            match c {
                Color::Rgb { r, g, b } => u16::from(r) + u16::from(g) + u16::from(b),
                other => panic!("expected Color::Rgb, got {other:?}"),
            }
        }

        // A short stream exiting at the bottom keeps its own exiting_length even after
        // a much longer stream spawns above and overwrites `col.length`.
        let mut field = MatrixField::with_seed(2, 12, test_opts(), 1);
        let col = &mut field.streams[0];
        col.length = 30;
        col.exiting_length = 4;
        col.spawning_remaining = 0;
        col.glyphs = vec![None; 12];
        col.heads = vec![false; 12];
        col.glyphs[9..12].fill(Some('ｦ'));
        field.recompose();
        let tail_luma = luma(field.cells()[9 * 2].fg.unwrap());
        let bottom_luma = luma(field.cells()[11 * 2].fg.unwrap());
        assert!(
            bottom_luma > tail_luma * 2,
            "exiting short stream should not snap dim because of newer upper stream: bottom={bottom_luma}, tail={tail_luma}"
        );

        // Old-style spawning updates `spawning_remaining` so row 0 stays bright while spawning.
        let mut old_opts = test_opts();
        old_opts.old_style = true;
        let mut old = MatrixField::with_seed(2, 12, old_opts, 1);
        old.streams[0].old_emitting = false;
        old.streams[0].old_remaining = 0;
        old.step();
        old.step();
        assert!(old.streams[0].spawning_remaining > 0 || old.streams[0].length <= 2);
        let row0 = old.cells()[0].fg.unwrap();
        let row1 = old.cells()[2].fg.unwrap();
        assert!(luma(row1) >= luma(row0));
    }

    #[test]
    fn depth_parallax_dims_slow_columns_and_softens_background_heads() {
        fn luma(c: Color) -> u16 {
            match c {
                Color::Rgb { r, g, b } => u16::from(r) + u16::from(g) + u16::from(b),
                other => panic!("expected Color::Rgb, got {other:?}"),
            }
        }

        let (fg_head, fg_head_int) = shade_truecolor_cell(
            (0, 0, 0),
            false,
            (0, 255, 70),
            true,
            true,
            1.0,
            1.0,
            0.0,
            BoldMode::Occasional,
            false,
        );
        let (mid_head, mid_head_int) = shade_truecolor_cell(
            (0, 0, 0),
            false,
            (0, 255, 70),
            true,
            true,
            1.0,
            0.69,
            0.0,
            BoldMode::Occasional,
            false,
        );
        let (bg_head, bg_head_int) = shade_truecolor_cell(
            (0, 0, 0),
            false,
            (0, 255, 70),
            true,
            true,
            1.0,
            0.38,
            0.0,
            BoldMode::Occasional,
            false,
        );
        assert!(luma(fg_head) > luma(mid_head));
        assert!(luma(mid_head) > luma(bg_head));
        assert_eq!(fg_head_int, Intensity::Bold);
        assert_eq!(mid_head_int, Intensity::Bold);
        assert_eq!(bg_head_int, Intensity::Normal);

        // BoldMode::All keeps slow background heads bold instead of inverting below their trail.
        let (_, all_bold_bg_head_int) = shade_truecolor_cell(
            (0, 0, 0),
            false,
            (0, 255, 70),
            true,
            true,
            1.0,
            0.38,
            0.0,
            BoldMode::All,
            false,
        );
        assert_eq!(all_bold_bg_head_int, Intensity::Bold);
        let (ansi_all_bold_head, ansi_all_bold_int) = shade_ansi_cell(
            Color::Green,
            true,
            true,
            1.0,
            0.38,
            0.0,
            BoldMode::All,
            false,
        );
        assert_eq!(ansi_all_bold_head, Color::White);
        assert_eq!(ansi_all_bold_int, Intensity::Bold);

        let (fg_body, _) = shade_truecolor_cell(
            (0, 0, 0),
            false,
            (0, 255, 70),
            false,
            false,
            0.7,
            1.0,
            0.0,
            BoldMode::Occasional,
            false,
        );
        let (bg_body, _) = shade_truecolor_cell(
            (0, 0, 0),
            false,
            (0, 255, 70),
            false,
            false,
            0.7,
            0.38,
            0.0,
            BoldMode::Occasional,
            false,
        );
        assert!(luma(fg_body) > luma(bg_body));

        let (ansi_bg_head, ansi_bg_head_int) = shade_ansi_cell(
            Color::Green,
            true,
            true,
            1.0,
            0.38,
            0.0,
            BoldMode::Occasional,
            false,
        );
        assert_eq!(ansi_bg_head, Color::Green);
        assert_eq!(ansi_bg_head_int, Intensity::Normal);
    }

    #[test]
    fn phosphor_flash_brightens_mutated_glyphs_and_respects_no_flash() {
        fn luma(c: Color) -> u16 {
            match c {
                Color::Rgb { r, g, b } => u16::from(r) + u16::from(g) + u16::from(b),
                other => panic!("expected Color::Rgb, got {other:?}"),
            }
        }

        let (flashed, flash_int) = shade_truecolor_cell(
            (0, 0, 0),
            false,
            (0, 255, 70),
            false,
            true,
            0.4,
            0.7,
            1.0,
            BoldMode::Occasional,
            false,
        );
        let (unflashed, _) = shade_truecolor_cell(
            (0, 0, 0),
            false,
            (0, 255, 70),
            false,
            true,
            0.4,
            0.7,
            0.0,
            BoldMode::Occasional,
            false,
        );
        assert!(luma(flashed) > luma(unflashed));
        assert_eq!(flash_int, Intensity::Bold);

        // Background trail flashes are depth-attenuated so they stay dimmer/softer than their head.
        let (bg_head, _) = shade_truecolor_cell(
            (0, 0, 0),
            false,
            (0, 255, 70),
            true,
            true,
            1.0,
            0.38,
            0.0,
            BoldMode::Occasional,
            false,
        );
        let (bg_flashed, bg_flash_int) = shade_truecolor_cell(
            (0, 0, 0),
            false,
            (0, 255, 70),
            false,
            true,
            0.9,
            0.38,
            1.0,
            BoldMode::Occasional,
            false,
        );
        assert!(luma(bg_flashed) < luma(bg_head));
        assert_eq!(bg_flash_int, Intensity::Normal);

        // ANSI flash lifts foreground to Bold and background Dim to Normal (not exceeding head).
        let (_, ansi_fg_flash) = shade_ansi_cell(
            Color::Green,
            false,
            true,
            0.2,
            1.0,
            1.0,
            BoldMode::Occasional,
            false,
        );
        let (_, ansi_bg_flash) = shade_ansi_cell(
            Color::Green,
            false,
            true,
            0.2,
            0.38,
            1.0,
            BoldMode::Occasional,
            false,
        );
        assert_eq!(ansi_fg_flash, Intensity::Bold);
        assert_eq!(ansi_bg_flash, Intensity::Normal);

        let mut opts = test_opts();
        opts.shimmer = ShimmerMode::Intense;
        opts.flash = true;
        let mut field = MatrixField::with_seed(40, 24, opts, 33);
        let mut saw_flash = false;
        for _ in 0..50 {
            field.step();
            if field
                .streams
                .iter()
                .any(|c| c.flashes.iter().any(|&f| f > 0))
            {
                saw_flash = true;
                break;
            }
        }
        assert!(
            saw_flash,
            "expected glyph mutation to trigger phosphor flash"
        );

        // Lambda mode never changes glyph identity, so it must not strobe with flashes.
        let mut lambda_opts = test_opts();
        lambda_opts.charset = Charset::Lambda;
        lambda_opts.shimmer = ShimmerMode::Intense;
        lambda_opts.flash = true;
        let mut lambda = MatrixField::with_seed(20, 16, lambda_opts, 33);
        for _ in 0..40 {
            lambda.step();
            assert!(lambda
                .streams
                .iter()
                .all(|c| c.flashes.iter().all(|&f| f == 0)));
        }

        let mut no_flash_opts = test_opts();
        no_flash_opts.shimmer = ShimmerMode::Intense;
        no_flash_opts.flash = false;
        let mut no_flash = MatrixField::with_seed(40, 24, no_flash_opts, 33);
        for _ in 0..50 {
            no_flash.step();
            assert!(no_flash
                .streams
                .iter()
                .all(|c| c.flashes.iter().all(|&f| f == 0)));
        }
    }

    #[test]
    fn japanese_glyphs_are_single_width_and_dense_populates_odd_columns() {
        assert!(
            JAPANESE_GLYPHS
                .iter()
                .chain(JAPANESE_SYMBOLS.iter())
                .all(|ch| ch.width() == Some(1)),
            "all Matrix rain glyphs must be single-cell width for dense columns"
        );
        assert!(JAPANESE_GLYPHS.contains(&'ｦ'));
        assert!(JAPANESE_SYMBOLS.contains(&':'));

        let mut field = MatrixField::with_seed(21, 12, test_opts(), 77);
        assert_eq!(field.streams.len(), 21);
        for _ in 0..30 {
            field.step();
        }
        let mut initial_buf = Vec::new();
        field.render_diff(&mut initial_buf).unwrap();

        let has_odd_col = (0..12).any(|y| {
            (1..21)
                .step_by(2)
                .any(|x| field.cells()[y * 21 + x].fg.is_some())
        });
        assert!(has_odd_col, "dense mode should populate odd columns");

        // Snapshot even-column glyphs before toggling to spaced mode while paused.
        let snapshot_even = |f: &MatrixField| -> Vec<Vec<char>> {
            (0..12)
                .map(|y| {
                    (0..21)
                        .step_by(2)
                        .map(|x| f.cells()[y * 21 + x].ch)
                        .collect()
                })
                .collect()
        };
        let even_before = snapshot_even(&field);

        field.paused = true;
        field.toggle_dense();
        assert!(!field.opts.dense);
        assert_eq!(field.streams.len(), 11);
        let spaced_has_odd = (0..12).any(|y| {
            (1..21)
                .step_by(2)
                .any(|x| field.cells()[y * 21 + x].fg.is_some())
        });
        assert!(
            !spaced_has_odd,
            "spaced mode should keep odd columns blank as gutters"
        );
        assert_eq!(
            snapshot_even(&field),
            even_before,
            "even-column streams should stay at their exact x coordinates when switching to spaced"
        );

        // render_diff emits updates to clear vacated odd columns even while paused.
        let mut clear_buf = Vec::new();
        field.render_diff(&mut clear_buf).unwrap();
        assert!(!clear_buf.is_empty());

        // Toggling back to dense preserves even-column streams across the full width.
        field.toggle_dense();
        assert!(field.opts.dense);
        assert_eq!(field.streams.len(), 21);
        assert_eq!(
            snapshot_even(&field),
            even_before,
            "even-column streams should stay at their exact x coordinates when switching back to dense"
        );
    }

    #[test]
    fn frame_interval_decreases_monotonically_with_speed() {
        let mut field = MatrixField::with_seed(20, 10, test_opts(), 1);
        field.opts.speed = 0;
        assert_eq!(field.frame_interval(), Duration::from_millis(110));
        field.opts.speed = 7;
        assert_eq!(field.frame_interval(), Duration::from_millis(40));
        field.opts.speed = 10;
        assert_eq!(field.frame_interval(), Duration::from_millis(10));

        for s in 0..10 {
            field.opts.speed = s;
            let slower = field.frame_interval();
            field.opts.speed = s + 1;
            let faster = field.frame_interval();
            assert!(
                faster < slower,
                "expected speed {} ({faster:?}) to be faster than speed {s} ({slower:?})",
                s + 1
            );
        }
    }
}
