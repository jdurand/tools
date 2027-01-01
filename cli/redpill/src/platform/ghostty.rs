//! Ghostty terminal adapter for native AppleScript font resizing on macOS.
//!
//! Addresses the exact Ghostty terminal surface by ID (discovered via TTY or
//! tmux `client_tty`) so resizing is atomic and resets cleanly even when
//! `--lock` moves focus elsewhere.

use crate::font_size::FontSizeSpec;
use crate::platform::{command_exists, FontController};
use std::ffi::CStr;
use std::io::Write;
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

const GHOSTTY_FONT_SCRIPT: &str = r#"on run argv
  set actionName to item 1 of argv
  set terminalID to item 2 of argv
  set terminalTTY to item 3 of argv
  tell application "Ghostty"
    if terminalID is "" then
      set matches to every terminal whose tty is terminalTTY
      if (count of matches) is not 1 then error "Cannot identify the redpill terminal"
      set targetTerminal to item 1 of matches
    else
      set targetTerminal to terminal id terminalID
    end if
    if not (perform action actionName on targetTerminal) then error "Font action failed"
    return id of targetTerminal
  end tell
end run
"#;

pub fn is_ghostty() -> bool {
    std::env::var("TERM_PROGRAM")
        .map(|v| v == "ghostty")
        .unwrap_or(false)
        || std::env::var_os("GHOSTTY_RESOURCES_DIR")
            .map(|v| !v.is_empty())
            .unwrap_or(false)
}

fn current_terminal_tty() -> Option<String> {
    if std::env::var_os("TMUX").is_some_and(|v| !v.is_empty()) {
        let out = Command::new("tmux")
            .args(["display-message", "-p", "#{client_tty}"])
            .output()
            .ok()?;
        if out.status.success() {
            let tty = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !tty.is_empty() {
                return Some(tty);
            }
        }
        return None;
    }

    #[cfg(unix)]
    {
        for fd in [libc::STDIN_FILENO, libc::STDOUT_FILENO] {
            // SAFETY: ttyname returns a pointer to a static null-terminated C string or null.
            let ptr = unsafe { libc::ttyname(fd) };
            if !ptr.is_null() {
                let s = unsafe { CStr::from_ptr(ptr) }.to_string_lossy().to_string();
                if !s.is_empty() {
                    return Some(s);
                }
            }
        }
    }
    None
}

fn ghostty_font_action(action: &str, terminal_id: &str, terminal_tty: &str) -> Option<String> {
    let mut child = Command::new("osascript")
        .args(["-", action, terminal_id, terminal_tty])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(GHOSTTY_FONT_SCRIPT.as_bytes());
    }
    let out = child.wait_with_output().ok()?;
    if out.status.success() {
        Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        None
    }
}

pub struct GhosttyFontController {
    terminal_id: Option<String>,
    terminal_tty: String,
}

impl Default for GhosttyFontController {
    fn default() -> Self {
        Self::new()
    }
}

impl GhosttyFontController {
    pub fn new() -> Self {
        Self {
            terminal_id: None,
            terminal_tty: String::new(),
        }
    }
}

impl FontController for GhosttyFontController {
    fn name(&self) -> &'static str {
        "macos-ghostty"
    }

    fn is_available(&self) -> bool {
        cfg!(target_os = "macos") && is_ghostty() && command_exists("osascript")
    }

    fn supports_unfocused_reset(&self) -> bool {
        true
    }

    fn apply(&mut self, spec: FontSizeSpec) -> bool {
        if let FontSizeSpec::Delta(0) = spec {
            return true;
        }
        let action = match spec {
            FontSizeSpec::Absolute(n) => format!("set_font_size:{n}"),
            FontSizeSpec::Delta(d) if d > 0 => format!("increase_font_size:{d}"),
            FontSizeSpec::Delta(d) => format!("decrease_font_size:{}", d.unsigned_abs()),
        };
        let Some(tty) = current_terminal_tty() else {
            return false;
        };
        if let Some(id) = ghostty_font_action(&action, "", &tty) {
            self.terminal_id = Some(id);
            self.terminal_tty = tty;
            thread::sleep(Duration::from_millis(80));
            true
        } else {
            eprintln!("redpill: could not set Ghostty font size");
            false
        }
    }

    fn reset(&mut self) {
        if let Some(id) = self.terminal_id.take() {
            if ghostty_font_action("reset_font_size", &id, &self.terminal_tty).is_none() {
                eprintln!("redpill: could not reset Ghostty font size");
            }
        }
    }
}
