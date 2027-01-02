//! Native Rust Matrix digital rain engine with multi-stream columns,
//! transparent terminal background, diff-buffered rendering, optional live
//! glyph mutation (`-k`), classic scrolling (`-o`), and centered banner (`-M`).

use crate::cli::{BoldMode, CharsetPreference, ShimmerMode};
use crate::theme::{has_japanese_font_support, MatrixColor};
use crossterm::{
    cursor, queue,
    style::{Attribute, Color, Print, SetAttribute, SetForegroundColor},
    terminal::{Clear, ClearType},
};
use std::io::{self, Write};
use std::time::Duration;
use unicode_width::UnicodeWidthChar;

/// Half-width katakana (U+FF66..=U+FF9D) plus digits 0-9, matching classic
/// Matrix rain and the original matrix-nap katakana set.
const JAPANESE_GLYPHS: &[char] = &[
    'ｦ', 'ｧ', 'ｨ', 'ｩ', 'ｪ', 'ｫ', 'ｬ', 'ｭ', 'ｮ', 'ｯ', 'ｰ', 'ｱ', 'ｲ', 'ｳ', 'ｴ', 'ｵ', 'ｶ', 'ｷ', 'ｸ',
    'ｹ', 'ｺ', 'ｻ', 'ｼ', 'ｽ', 'ｾ', 'ｿ', 'ﾀ', 'ﾁ', 'ﾂ', 'ﾃ', 'ﾄ', 'ﾅ', 'ﾆ', 'ﾇ', 'ﾈ', 'ﾉ', 'ﾊ', 'ﾋ',
    'ﾌ', 'ﾍ', 'ﾎ', 'ﾏ', 'ﾐ', 'ﾑ', 'ﾒ', 'ﾓ', 'ﾔ', 'ﾕ', 'ﾖ', 'ﾗ', 'ﾘ', 'ﾙ', 'ﾚ', 'ﾛ', 'ﾜ', 'ﾝ', '0',
    '1', '2', '3', '4', '5', '6', '7', '8', '9',
];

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
            Self::Japanese => JAPANESE_GLYPHS[rng.usize(..JAPANESE_GLYPHS.len())],
            Self::Ascii => rng.u8(33..=126) as char,
            Self::Lambda => 'λ',
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Cell {
    pub ch: char,
    pub fg: Option<Color>,
    pub bold: bool,
    /// Trailing half of a double-width character (must not be overwritten by `render_diff`).
    pub continuation: bool,
}

impl Cell {
    const BLANK: Self = Self {
        ch: ' ',
        fg: None,
        bold: false,
        continuation: false,
    };

    const CONTINUATION: Self = Self {
        ch: ' ',
        fg: None,
        bold: false,
        continuation: true,
    };
}

#[derive(Debug, Clone)]
struct Column {
    /// Target length of the stream currently entering at row 0.
    length: usize,
    /// Remaining glyphs to feed into the stream entering at row 0 before detaching.
    spawning_remaining: usize,
    /// Blank ticks to wait while row 0 is empty before starting the next stream.
    spaces: i32,
    /// Per-column update period (1..=3 in async mode, 1 in sync mode).
    speed: u8,
    /// Tick counter for async mode.
    tick: u8,
    /// Per-row glyph buffer (`None` = blank).
    glyphs: Vec<Option<char>>,
    /// Per-row white lead-head marker.
    heads: Vec<bool>,
    /// Per-row bold highlight bit (used in `BoldMode::Occasional`).
    bolds: Vec<bool>,
    /// Per-row color for rainbow mode (`-r`).
    rainbow_colors: Vec<Color>,
    /// Old-style (`-o`) emitter state.
    old_emitting: bool,
    old_remaining: i32,
}

impl Column {
    fn new(rows: usize, rng: &mut fastrand::Rng, async_scroll: bool) -> Self {
        let max_space = (rows as i32).max(2);
        let initial_space = rng.i32(0..max_space);
        let length = random_stream_length(rows, rng);
        let speed = if async_scroll { rng.u8(1..=3) } else { 1 };
        Self {
            length,
            spawning_remaining: 0,
            spaces: initial_space,
            speed,
            tick: 0,
            glyphs: vec![None; rows],
            heads: vec![false; rows],
            bolds: vec![false; rows],
            rainbow_colors: vec![Color::Green; rows],
            old_emitting: false,
            old_remaining: initial_space,
        }
    }

    fn resize(&mut self, rows: usize, rng: &mut fastrand::Rng) {
        self.glyphs.resize(rows, None);
        self.heads.resize(rows, false);
        self.bolds.resize(rows, false);
        self.rainbow_colors.resize(rows, Color::Green);
        if self.length > rows {
            self.length = random_stream_length(rows, rng);
        }
        self.spawning_remaining = self.spawning_remaining.min(self.length);
    }
}

fn random_stream_length(rows: usize, rng: &mut fastrand::Rng) -> usize {
    let min_len = 3.min(rows).max(1);
    let max_len = rows.saturating_sub(3).max(min_len);
    rng.usize(min_len..=max_len)
}

fn random_gap(rows: usize, rng: &mut fastrand::Rng) -> i32 {
    let max_gap = (rows as i32).max(2);
    rng.i32(1..=max_gap)
}

fn random_rainbow_color(rng: &mut fastrand::Rng) -> Color {
    let palette = MatrixColor::RAINBOW;
    palette[rng.usize(..palette.len())].to_crossterm()
}

pub struct MatrixOptions {
    pub color: MatrixColor,
    pub rainbow: bool,
    pub bold: BoldMode,
    pub charset: Charset,
    pub async_scroll: bool,
    pub speed: u8,
    pub old_style: bool,
    pub shimmer: ShimmerMode,
    pub message: Option<String>,
}

pub struct MatrixField {
    cols: usize,
    rows: usize,
    /// Active rain streams placed on even columns (0, 2, 4, ...) for clean spacing.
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
        let stream_count = cols.div_ceil(2);
        let streams = (0..stream_count)
            .map(|_| Column::new(rows, &mut rng, opts.async_scroll))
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
        let stream_count = cols.div_ceil(2);
        for col in &mut self.streams {
            col.resize(rows, &mut self.rng);
        }
        while self.streams.len() < stream_count {
            self.streams
                .push(Column::new(rows, &mut self.rng, self.opts.async_scroll));
        }
        self.streams.truncate(stream_count);
        let size = cols.saturating_mul(rows);
        self.prev = vec![Cell::BLANK; size];
        self.curr = vec![Cell::BLANK; size];
        // Recompose immediately so paused frames and banners remain visible after resize.
        self.compose_frame();
    }

    pub fn toggle_async(&mut self) {
        self.opts.async_scroll = !self.opts.async_scroll;
        for col in &mut self.streams {
            col.speed = if self.opts.async_scroll {
                self.rng.u8(1..=3)
            } else {
                1
            };
            col.tick = 0;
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

        for col in &mut self.streams {
            if async_scroll {
                col.tick = col.tick.wrapping_add(1);
                if col.tick < col.speed {
                    continue;
                }
                col.tick = 0;
            }

            if old_style {
                step_old_style(col, rows, charset, shimmer, &mut self.rng);
            } else {
                step_modern(col, rows, charset, shimmer, &mut self.rng);
            }
        }

        self.compose_frame();
    }

    fn compose_frame(&mut self) {
        self.curr.fill(Cell::BLANK);
        let body_color = self.opts.color.to_crossterm();
        let rainbow = self.opts.rainbow;
        let bold_mode = self.opts.bold;

        for (stream_idx, col) in self.streams.iter().enumerate() {
            let x = stream_idx * 2;
            if x >= self.cols {
                break;
            }
            for y in 0..self.rows {
                let Some(ch) = col.glyphs[y] else {
                    continue;
                };
                let (fg, bold) = if col.heads[y] {
                    let head_bold = !matches!(bold_mode, BoldMode::None);
                    (Some(Color::White), head_bold)
                } else {
                    let fg = if rainbow {
                        col.rainbow_colors[y]
                    } else {
                        body_color
                    };
                    let bold = match bold_mode {
                        BoldMode::All => true,
                        BoldMode::None => false,
                        BoldMode::Occasional => col.bolds[y],
                    };
                    (Some(fg), bold)
                };

                self.curr[y * self.cols + x] = Cell {
                    ch,
                    fg,
                    bold,
                    continuation: false,
                };
            }
        }

        // Optional `-M <message>` centered banner overlay.
        if let Some(msg) = self.opts.message.as_deref() {
            overlay_message(
                &mut self.curr,
                self.cols,
                self.rows,
                msg,
                if self.opts.rainbow {
                    Color::White
                } else {
                    body_color
                },
            );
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
        let mut last_bold = false;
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
                    if last_fg.is_some() || last_bold || need_reset {
                        queue!(out, SetAttribute(Attribute::Reset))?;
                        last_fg = None;
                        last_bold = false;
                        need_reset = false;
                    }
                    queue!(out, Print(' '))?;
                } else {
                    if cell.bold != last_bold {
                        if cell.bold {
                            queue!(out, SetAttribute(Attribute::Bold))?;
                        } else {
                            queue!(out, SetAttribute(Attribute::NormalIntensity))?;
                        }
                        last_bold = cell.bold;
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
            bold: true,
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
        col.heads[bottom] = false;

        // Extend stream head by one row downward.
        if bottom + 1 < rows {
            let next_y = bottom + 1;
            col.glyphs[next_y] = Some(charset.random_char(rng));
            col.heads[next_y] = true;
            col.bolds[next_y] = rng.u8(0..4) == 0;
            col.rainbow_colors[next_y] = random_rainbow_color(rng);
        }

        // Shimmer: periodically mutate characters inside the falling trail.
        let mutate_period = match shimmer {
            ShimmerMode::Subtle => Some(24),
            ShimmerMode::Intense => Some(8),
            ShimmerMode::Off => None,
        };
        if let Some(period) = mutate_period {
            for glyph in &mut col.glyphs[top..=bottom] {
                if rng.u8(0..period) == 0 {
                    *glyph = Some(charset.random_char(rng));
                }
            }
        }

        // Either keep growing from row 0 until target length is reached, or
        // advance the tail by erasing `top`.
        if top == 0 && col.spawning_remaining > 0 {
            col.spawning_remaining -= 1;
            if col.spawning_remaining == 0 {
                col.spaces = random_gap(rows, rng);
            }
        } else {
            col.glyphs[top] = None;
            col.heads[top] = false;
            col.bolds[top] = false;
        }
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
            col.rainbow_colors[0] = random_rainbow_color(rng);
            col.spawning_remaining = col.length.saturating_sub(1);
            if col.spawning_remaining == 0 {
                col.spaces = random_gap(rows, rng);
            }
        }
    }
}

fn step_old_style(
    col: &mut Column,
    rows: usize,
    charset: Charset,
    shimmer: ShimmerMode,
    rng: &mut fastrand::Rng,
) {
    if rows == 0 {
        return;
    }
    // Shift column downward by one row.
    for y in (1..rows).rev() {
        col.glyphs[y] = col.glyphs[y - 1];
        col.bolds[y] = col.bolds[y - 1];
        col.rainbow_colors[y] = col.rainbow_colors[y - 1];
    }

    if col.old_remaining <= 0 {
        col.old_emitting = !col.old_emitting;
        col.old_remaining = if col.old_emitting {
            random_stream_length(rows, rng) as i32
        } else {
            random_gap(rows, rng)
        };
    }

    col.old_remaining -= 1;
    if col.old_emitting {
        col.glyphs[0] = Some(charset.random_char(rng));
        col.bolds[0] = rng.u8(0..4) == 0;
        col.rainbow_colors[0] = random_rainbow_color(rng);
    } else {
        col.glyphs[0] = None;
        col.bolds[0] = false;
    }

    // Apply shimmer mutation to occupied cells in old-style mode as well.
    let mutate_period = match shimmer {
        ShimmerMode::Subtle => Some(24),
        ShimmerMode::Intense => Some(8),
        ShimmerMode::Off => None,
    };
    if let Some(period) = mutate_period {
        for glyph in &mut col.glyphs {
            if glyph.is_some() && rng.u8(0..period) == 0 {
                *glyph = Some(charset.random_char(rng));
            }
        }
    }

    // In old-style mode, highlight the bottom-most cell of each contiguous run.
    for y in 0..rows {
        col.heads[y] = col.glyphs[y].is_some() && (y + 1 < rows && col.glyphs[y + 1].is_none());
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
                JAPANESE_GLYPHS.contains(&cell.ch),
                "unexpected non-katakana glyph: {:?}",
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
        assert!(active.iter().all(|c| c.ch == 'λ' && c.bold));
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
        let mut field = MatrixField::with_seed(60, 20, opts, 17);
        let speeds: Vec<u8> = field.streams.iter().map(|c| c.speed).collect();
        assert!(speeds.iter().all(|&s| (1..=3).contains(&s)));
        assert!(
            speeds.contains(&1) && speeds.contains(&2) && speeds.contains(&3),
            "expected columns across speeds 1..=3, got {speeds:?}"
        );

        field.toggle_async();
        assert!(!field.opts.async_scroll);
        assert!(field.streams.iter().all(|c| c.speed == 1));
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
