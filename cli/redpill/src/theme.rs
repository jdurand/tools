//! Theme color lookup and Japanese katakana font detection.

use crossterm::style::Color;
use std::fmt;
use std::path::Path;
use std::process::Command;
use std::str::FromStr;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatrixColor {
    Green,
    Red,
    Blue,
    White,
    Yellow,
    Cyan,
    Magenta,
    Black,
}

impl MatrixColor {
    pub const RAINBOW: [MatrixColor; 6] = [
        MatrixColor::Green,
        MatrixColor::Blue,
        MatrixColor::Yellow,
        MatrixColor::Cyan,
        MatrixColor::Magenta,
        MatrixColor::Red,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Green => "green",
            Self::Red => "red",
            Self::Blue => "blue",
            Self::White => "white",
            Self::Yellow => "yellow",
            Self::Cyan => "cyan",
            Self::Magenta => "magenta",
            Self::Black => "black",
        }
    }

    pub fn to_crossterm(self) -> Color {
        match self {
            Self::Green => Color::Green,
            Self::Red => Color::Red,
            Self::Blue => Color::Blue,
            Self::White => Color::White,
            Self::Yellow => Color::Yellow,
            Self::Cyan => Color::Cyan,
            Self::Magenta => Color::Magenta,
            Self::Black => Color::Black,
        }
    }

    /// Vivid phosphor base RGB for 24-bit truecolor gradient shading.
    /// Returns `None` for `Black` (used on light terminals), which stays on ANSI palette colors.
    pub fn base_rgb(self) -> Option<(u8, u8, u8)> {
        match self {
            Self::Green => Some((0, 255, 70)),
            Self::Red => Some((255, 50, 60)),
            Self::Blue => Some((60, 140, 255)),
            Self::White => Some((235, 235, 235)),
            Self::Yellow => Some((255, 225, 50)),
            Self::Cyan => Some((0, 235, 255)),
            Self::Magenta => Some((245, 70, 245)),
            Self::Black => None,
        }
    }
}

/// Pure helper for detecting 24-bit RGB support from terminal environment variables.
pub fn supports_truecolor_from(
    colorterm: Option<&str>,
    term: Option<&str>,
    term_program: Option<&str>,
) -> bool {
    if let Some(v) = colorterm {
        let v = v.to_ascii_lowercase();
        if v.contains("truecolor") || v.contains("24bit") {
            return true;
        }
    }
    if let Some(v) = term {
        let v = v.to_ascii_lowercase();
        if v.ends_with("-direct") || v.contains("ghostty") || v.contains("kitty") {
            return true;
        }
    }
    if let Some(v) = term_program {
        let v = v.to_ascii_lowercase();
        if matches!(
            v.as_str(),
            "rex" | "ghostty" | "iterm.app" | "wezterm" | "alacritty" | "rio" | "warpterminal"
        ) {
            return true;
        }
    }
    false
}

/// Detect whether the current terminal advertises 24-bit RGB (`truecolor`) support.
pub fn supports_truecolor() -> bool {
    supports_truecolor_from(
        std::env::var("COLORTERM").ok().as_deref(),
        std::env::var("TERM").ok().as_deref(),
        std::env::var("TERM_PROGRAM").ok().as_deref(),
    )
}

/// Runtime terminal background color queried via OSC 11.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TerminalColors {
    pub bg: Option<(u8, u8, u8)>,
}

impl TerminalColors {
    /// Background RGB to fade tails into (defaults to pure black if not queried).
    pub fn bg_rgb(&self) -> (u8, u8, u8) {
        self.bg.unwrap_or((0, 0, 0))
    }

    /// True when the queried terminal background is perceptually light.
    pub fn is_light_bg(&self) -> bool {
        let Some((r, g, b)) = self.bg else {
            return false;
        };
        0.299 * f32::from(r) + 0.587 * f32::from(g) + 0.114 * f32::from(b) > 128.0
    }

    /// Resolve the vivid phosphor foreground RGB for `color`.
    /// On dark terminals `MatrixColor::Black` stays ANSI; on light terminals it fades cleanly.
    pub fn fg_rgb(&self, color: MatrixColor) -> Option<(u8, u8, u8)> {
        color
            .base_rgb()
            .or_else(|| self.is_light_bg().then_some((24, 24, 30)))
    }
}

fn parse_osc_channel(hex: &str) -> Option<u8> {
    let val = u16::from_str_radix(hex, 16).ok()?;
    match hex.len() {
        1 => Some((val * 0x11) as u8),
        2 => Some(val as u8),
        3 => Some((val >> 4) as u8),
        4 => Some((val >> 8) as u8),
        _ => None,
    }
}

/// Parse an X11/OSC color spec (`rgb:RRRR/GGGG/BBBB`, `rgb:RR/GG/BB`, or `#RRGGBB`).
pub fn parse_osc_rgb(spec: &str) -> Option<(u8, u8, u8)> {
    let s = spec.trim();
    if let Some(rest) = s.strip_prefix("rgb:").or_else(|| s.strip_prefix("RGB:")) {
        let mut parts = rest.split('/');
        let r = parse_osc_channel(parts.next()?)?;
        let g = parse_osc_channel(parts.next()?)?;
        let b = parse_osc_channel(parts.next()?)?;
        if parts.next().is_some() {
            return None;
        }
        return Some((r, g, b));
    }
    if let Some(hex) = s.strip_prefix('#') {
        if hex.len() == 6 {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            return Some((r, g, b));
        }
    }
    None
}

/// Parse OSC 11 (background) replies from a raw stdin buffer.
pub fn parse_osc_color_responses(buf: &[u8]) -> TerminalColors {
    let mut colors = TerminalColors::default();
    let mut i = 0;
    while i + 2 < buf.len() {
        if buf[i] == 0x1b && buf[i + 1] == b']' {
            let start = i + 2;
            let mut end = start;
            let mut next = buf.len();
            let mut terminated = false;
            while end < buf.len() {
                if buf[end] == 0x07 {
                    next = end + 1;
                    terminated = true;
                    break;
                }
                if buf[end] == 0x1b && end + 1 < buf.len() && buf[end + 1] == b'\\' {
                    next = end + 2;
                    terminated = true;
                    break;
                }
                end += 1;
            }
            if terminated {
                if let Ok(payload) = std::str::from_utf8(&buf[start..end]) {
                    if let Some(spec) = payload.strip_prefix("11;") {
                        if let Some(rgb) = parse_osc_rgb(spec) {
                            colors.bg = Some(rgb);
                        }
                    }
                }
                i = next;
                continue;
            }
        }
        i += 1;
    }
    colors
}

/// Detect the Primary Device Attributes (`DA1`: `\x1b[?...c`) sentinel reply.
pub fn has_da1_response(buf: &[u8]) -> bool {
    let mut i = 0;
    while i + 3 < buf.len() {
        if buf[i] == 0x1b && buf[i + 1] == b'[' && buf[i + 2] == b'?' {
            let mut j = i + 3;
            while j < buf.len() && (buf[j].is_ascii_digit() || buf[j] == b';') {
                j += 1;
            }
            if j < buf.len() && buf[j] == b'c' {
                return true;
            }
        }
        i += 1;
    }
    false
}

/// Query the terminal's background color (OSC 11) while raw mode is active,
/// using DA1 (`\x1b[c`) as a FIFO synchronization sentinel so unsupported
/// terminals return in milliseconds and no stray bytes leak into key input.
#[cfg(unix)]
pub fn probe_terminal_colors() -> TerminalColors {
    use std::io::Write;
    use std::time::{Duration, Instant};

    const QUERY: &[u8] = b"\x1b]11;?\x1b\\\x1b[c";

    let mut stdout = std::io::stdout();
    if stdout.write_all(QUERY).is_err() || stdout.flush().is_err() {
        return TerminalColors::default();
    }

    let deadline = Instant::now() + Duration::from_millis(100);
    let mut buf = Vec::with_capacity(512);
    let mut tmp = [0u8; 256];

    while buf.len() < 4096 {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        let timeout_ms = remaining.as_millis().min(100) as libc::c_int;
        let mut pfd = libc::pollfd {
            fd: libc::STDIN_FILENO,
            events: libc::POLLIN,
            revents: 0,
        };
        let ready = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
        if ready <= 0 || (pfd.revents & libc::POLLIN) == 0 {
            break;
        }
        let n = unsafe {
            libc::read(
                libc::STDIN_FILENO,
                tmp.as_mut_ptr().cast::<libc::c_void>(),
                tmp.len(),
            )
        };
        if n <= 0 {
            break;
        }
        buf.extend_from_slice(&tmp[..n as usize]);
        if has_da1_response(&buf) {
            break;
        }
    }

    parse_osc_color_responses(&buf)
}

#[cfg(not(unix))]
pub fn probe_terminal_colors() -> TerminalColors {
    TerminalColors::default()
}

impl fmt::Display for MatrixColor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for MatrixColor {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "green" => Ok(Self::Green),
            "red" => Ok(Self::Red),
            "blue" => Ok(Self::Blue),
            "white" => Ok(Self::White),
            "yellow" => Ok(Self::Yellow),
            "cyan" => Ok(Self::Cyan),
            "magenta" => Ok(Self::Magenta),
            "black" => Ok(Self::Black),
            other => Err(format!(
                "invalid color '{other}' (expected green, red, blue, white, yellow, cyan, magenta, or black)"
            )),
        }
    }
}

/// Read the active dotfiles theme color, preferring `themes/current/redpill` and
/// falling back to `themes/current/matrix-nap`, then `cyan`.
pub fn default_theme_color() -> MatrixColor {
    default_theme_source().0
}

/// Returns `(color, source_path)` where `source_path` is `Some(path)` if a
/// theme palette file was loaded, or `None` when using the built-in default.
pub fn default_theme_source() -> (MatrixColor, Option<std::path::PathBuf>) {
    match dirs::home_dir() {
        Some(home) => default_theme_source_from(&home),
        None => (MatrixColor::Cyan, None),
    }
}

pub fn default_theme_color_from(home: &Path) -> MatrixColor {
    default_theme_source_from(home).0
}

pub fn default_theme_source_from(home: &Path) -> (MatrixColor, Option<std::path::PathBuf>) {
    let theme_dir = home.join(".dotfiles/themes/current");
    for filename in ["redpill", "matrix-nap"] {
        let path = theme_dir.join(filename);
        if let Ok(contents) = std::fs::read_to_string(&path) {
            if let Some(first_line) = contents.lines().next() {
                if let Ok(color) = MatrixColor::from_str(first_line) {
                    return (color, Some(path));
                }
            }
        }
    }
    (MatrixColor::Cyan, None)
}

/// Detect whether half-width katakana (U+FF66 `ｦ`) is supported by a local font.
pub fn has_japanese_font_support() -> bool {
    if cfg!(target_os = "macos") {
        // macOS ships Hiragino Sans / Apple SD Gothic Neo with half-width katakana by default.
        return true;
    }

    match Command::new("fc-list").arg(":charset=ff66").output() {
        Ok(out) if out.status.success() => !String::from_utf8_lossy(&out.stdout).trim().is_empty(),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    #[test]
    fn parses_all_named_colors_case_insensitively() {
        for (input, expected) in [
            ("green", MatrixColor::Green),
            ("RED", MatrixColor::Red),
            ("Blue", MatrixColor::Blue),
            ("white", MatrixColor::White),
            ("yellow", MatrixColor::Yellow),
            ("cyan", MatrixColor::Cyan),
            ("magenta", MatrixColor::Magenta),
            ("black", MatrixColor::Black),
        ] {
            assert_eq!(MatrixColor::from_str(input).unwrap(), expected);
        }
        assert!(MatrixColor::from_str("purple").is_err());
    }

    #[test]
    fn theme_prefers_redpill_then_matrix_nap_then_cyan() {
        let tmp = TempDir::new().unwrap();
        let dir = tmp.path().join(".dotfiles/themes/current");
        fs::create_dir_all(&dir).unwrap();

        assert_eq!(default_theme_color_from(tmp.path()), MatrixColor::Cyan);

        fs::write(dir.join("matrix-nap"), "magenta\n").unwrap();
        assert_eq!(default_theme_color_from(tmp.path()), MatrixColor::Magenta);

        fs::write(dir.join("redpill"), "green\n").unwrap();
        assert_eq!(default_theme_color_from(tmp.path()), MatrixColor::Green);

        // Invalid redpill file falls back to matrix-nap.
        fs::write(dir.join("redpill"), "not-a-color\n").unwrap();
        assert_eq!(default_theme_color_from(tmp.path()), MatrixColor::Magenta);
    }

    #[test]
    fn detects_truecolor_from_terminal_env_values() {
        assert!(supports_truecolor_from(Some("truecolor"), None, None));
        assert!(supports_truecolor_from(Some("24bit"), None, None));
        assert!(supports_truecolor_from(Some("TrueColor"), None, None));
        assert!(supports_truecolor_from(None, Some("xterm-direct"), None));
        assert!(supports_truecolor_from(None, Some("xterm-ghostty"), None));
        assert!(supports_truecolor_from(None, None, Some("rex")));
        assert!(supports_truecolor_from(None, None, Some("iTerm.app")));
        assert!(!supports_truecolor_from(
            Some("256color"),
            Some("xterm-256color"),
            Some("Apple_Terminal")
        ));
        assert!(!supports_truecolor_from(None, None, None));
    }

    #[test]
    fn parses_osc_11_response_and_da1_sentinel() {
        assert_eq!(
            parse_osc_rgb("rgb:1e1e/2020/2e2e"),
            Some((0x1e, 0x20, 0x2e))
        );
        assert_eq!(parse_osc_rgb("rgb:ff/00/80"), Some((0xff, 0x00, 0x80)));
        assert_eq!(parse_osc_rgb("rgb:f/0/8"), Some((0xff, 0x00, 0x88)));
        assert_eq!(parse_osc_rgb("#1e1e2e"), Some((0x1e, 0x1e, 0x2e)));
        assert_eq!(parse_osc_rgb("rgb:zz/00/00"), None);

        let reply = b"\x1b]11;rgb:0d0d/0d0d/1515\x1b\\\x1b[?62;22c";
        assert!(has_da1_response(reply));
        assert!(!has_da1_response(b"\x1b]11;rgb:0d0d/0d0d/1515\x1b\\"));

        let colors = parse_osc_color_responses(reply);
        assert_eq!(colors.bg, Some((0x0d, 0x0d, 0x15)));
        assert!(!colors.is_light_bg());
        assert_eq!(
            colors.fg_rgb(MatrixColor::Green),
            MatrixColor::Green.base_rgb()
        );
        assert_eq!(colors.fg_rgb(MatrixColor::Black), None);

        // ST-terminated reply at exact end of buffer is still parsed cleanly.
        let st_only = parse_osc_color_responses(b"\x1b]11;rgb:1e1e/1e1e/2e2e\x1b\\");
        assert_eq!(st_only.bg, Some((0x1e, 0x1e, 0x2e)));

        let light = TerminalColors {
            bg: Some((240, 240, 245)),
        };
        assert!(light.is_light_bg());
        assert!(light.fg_rgb(MatrixColor::Black).is_some());
    }
}
