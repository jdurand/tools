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
}
