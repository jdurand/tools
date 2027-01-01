//! Temporary terminal font size parsing and RAII guard over platform `FontController` adapters.

use crate::platform::{font_controller_adapters, FontController};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FontSizeSpec {
    Absolute(u16),
    Delta(i16),
}

pub fn parse_font_size(raw: &str) -> Result<FontSizeSpec, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("--font-size requires a numeric size or delta (e.g., 12, -3, +4)".into());
    }
    if let Some(rest) = trimmed.strip_prefix('+') {
        if rest.is_empty() || !rest.bytes().all(|b| b.is_ascii_digit()) {
            return Err(format!(
                "invalid --font-size '{raw}' (expected numeric size or delta, e.g. 12, -3, +4)"
            ));
        }
        let n: i16 = rest
            .parse()
            .map_err(|_| format!("--font-size '{raw}' is out of range"))?;
        Ok(FontSizeSpec::Delta(n))
    } else if let Some(rest) = trimmed.strip_prefix('-') {
        if rest.is_empty() || !rest.bytes().all(|b| b.is_ascii_digit()) {
            return Err(format!(
                "invalid --font-size '{raw}' (expected numeric size or delta, e.g. 12, -3, +4)"
            ));
        }
        let n: i16 = rest
            .parse()
            .map_err(|_| format!("--font-size '{raw}' is out of range"))?;
        Ok(FontSizeSpec::Delta(-n))
    } else {
        if !trimmed.bytes().all(|b| b.is_ascii_digit()) {
            return Err(format!(
                "invalid --font-size '{raw}' (expected numeric size or delta, e.g. 12, -3, +4)"
            ));
        }
        let n: u16 = trimmed
            .parse()
            .map_err(|_| format!("--font-size '{raw}' is out of range"))?;
        if n == 0 {
            return Err("--font-size absolute size must be greater than 0".into());
        }
        Ok(FontSizeSpec::Absolute(n))
    }
}

pub fn parse_ghostty_base_font_size(contents: &str) -> Option<u16> {
    let mut found = None;
    for line in contents.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('#') {
            continue;
        }
        let Some((key, val)) = trimmed.split_once('=') else {
            continue;
        };
        if key.trim() != "font-size" {
            continue;
        }
        let digits: String = val
            .trim()
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .collect();
        if let Ok(sz) = digits.parse::<u16>() {
            if sz > 0 {
                found = Some(sz);
            }
        }
    }
    found
}

pub fn get_base_font_size() -> i32 {
    let cfg_path = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|h| h.join(".config")))
        .map(|d| d.join("ghostty/config"));

    if let Some(path) = cfg_path {
        if let Ok(contents) = std::fs::read_to_string(path) {
            if let Some(sz) = parse_ghostty_base_font_size(&contents) {
                return i32::from(sz);
            }
        }
    }
    15
}

pub struct FontSizeGuard {
    active: Option<Box<dyn FontController>>,
}

impl FontSizeGuard {
    pub fn none() -> Self {
        Self { active: None }
    }

    pub fn apply(spec: FontSizeSpec) -> Self {
        Self::apply_with_adapters(spec, font_controller_adapters())
    }

    pub fn apply_with_adapters(spec: FontSizeSpec, adapters: Vec<Box<dyn FontController>>) -> Self {
        if let FontSizeSpec::Delta(0) = spec {
            return Self::none();
        }
        for mut adapter in adapters {
            if adapter.is_available() {
                if adapter.apply(spec) {
                    return Self {
                        active: Some(adapter),
                    };
                }
                return Self::none();
            }
        }
        Self::none()
    }

    pub fn reset(&mut self) {
        if let Some(mut adapter) = self.active.take() {
            adapter.reset();
        }
    }

    /// Reset font size unless focus has moved away and the active adapter only
    /// supports global keystroke resets (which would zoom the newly focused app).
    pub fn reset_if_safe(&mut self, focus_lost: bool) {
        if focus_lost {
            if let Some(adapter) = self.active.as_ref() {
                if !adapter.supports_unfocused_reset() {
                    self.active = None;
                    eprintln!(
                        "redpill: skipping global font-size reset after focus loss to avoid zooming the newly focused window"
                    );
                    return;
                }
            }
        }
        self.reset();
    }
}

impl Drop for FontSizeGuard {
    fn drop(&mut self) {
        self.reset();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[test]
    fn parses_absolute_and_delta_font_sizes() {
        assert_eq!(parse_font_size("12").unwrap(), FontSizeSpec::Absolute(12));
        assert_eq!(parse_font_size("+4").unwrap(), FontSizeSpec::Delta(4));
        assert_eq!(parse_font_size("-3").unwrap(), FontSizeSpec::Delta(-3));
        assert_eq!(parse_font_size("+0").unwrap(), FontSizeSpec::Delta(0));
        assert!(parse_font_size("0").is_err());
        assert!(parse_font_size("").is_err());
        assert!(parse_font_size("abc").is_err());
        assert!(parse_font_size("--2").is_err());
    }

    #[test]
    fn parses_last_ghostty_font_size() {
        let cfg = "\
# comment
font-size = 13
theme = matrix
  font-size = 16.5
";
        assert_eq!(parse_ghostty_base_font_size(cfg), Some(16));
        assert_eq!(parse_ghostty_base_font_size("# font-size = 20\n"), None);
    }

    #[test]
    fn font_guard_selects_first_available_adapter_and_resets_on_drop() {
        struct MockFont {
            available: bool,
            log: Arc<Mutex<Vec<String>>>,
        }
        impl FontController for MockFont {
            fn name(&self) -> &'static str {
                "mock"
            }
            fn is_available(&self) -> bool {
                self.available
            }
            fn apply(&mut self, spec: FontSizeSpec) -> bool {
                self.log.lock().unwrap().push(format!("apply:{spec:?}"));
                true
            }
            fn reset(&mut self) {
                self.log.lock().unwrap().push("reset".into());
            }
        }

        let log = Arc::new(Mutex::new(Vec::new()));
        {
            let _guard = FontSizeGuard::apply_with_adapters(
                FontSizeSpec::Delta(-4),
                vec![
                    Box::new(MockFont {
                        available: false,
                        log: Arc::clone(&log),
                    }),
                    Box::new(MockFont {
                        available: true,
                        log: Arc::clone(&log),
                    }),
                ],
            );
        }
        assert_eq!(*log.lock().unwrap(), vec!["apply:Delta(-4)", "reset"]);
    }
}
