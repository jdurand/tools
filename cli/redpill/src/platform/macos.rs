//! macOS platform adapters: caffeinate, CoreGraphics/pmset display control,
//! AppleScript/CGSession locking, frontmost app focus tracking, and shortcut font zoom.

use crate::font_size::{get_base_font_size, FontSizeSpec};
use crate::platform::{
    command_exists, is_executable, DisplayController, FocusTracker, FontController, InhibitMode,
    ScreenLocker, SleepInhibitor,
};
use anyhow::{bail, Result};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::Duration;

#[cfg(target_os = "macos")]
#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGMainDisplayID() -> u32;
    fn CGDisplayIsAsleep(display: u32) -> u32;
}

pub struct CaffeinateInhibitor {
    child: Option<Child>,
}

impl Default for CaffeinateInhibitor {
    fn default() -> Self {
        Self::new()
    }
}

impl CaffeinateInhibitor {
    pub fn new() -> Self {
        Self { child: None }
    }
}

impl SleepInhibitor for CaffeinateInhibitor {
    fn name(&self) -> &'static str {
        "macos-caffeinate"
    }

    fn start(&mut self, mode: InhibitMode, duration: Option<Duration>, _reason: &str) -> bool {
        if !command_exists("caffeinate") {
            return false;
        }
        let mut cmd = Command::new("caffeinate");
        match mode {
            InhibitMode::DisplayAndSystem => {
                cmd.arg("-dimsu");
            }
            InhibitMode::SystemOnly => {
                // -i (idle sleep) and -s (system sleep on AC), NOT -d so displays can sleep.
                cmd.arg("-is");
            }
        }
        if let Some(dur) = duration {
            cmd.arg("-t").arg(dur.as_secs().to_string());
        }
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            // Isolate caffeinate from terminal-generated Ctrl+C (SIGINT) sent to
            // the foreground process group when wrapping interactive commands.
            cmd.process_group(0);
        }
        if let Ok(child) = cmd.spawn() {
            self.child = Some(child);
            return true;
        }
        false
    }

    fn is_alive(&mut self) -> bool {
        let Some(child) = self.child.as_mut() else {
            return true;
        };
        matches!(child.try_wait(), Ok(None))
    }

    fn stop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

pub struct MacDisplayController;

impl MacDisplayController {
    pub fn display_is_asleep() -> bool {
        #[cfg(target_os = "macos")]
        {
            // SAFETY: CoreGraphics C functions with no pointers or borrowed memory.
            unsafe { CGDisplayIsAsleep(CGMainDisplayID()) != 0 }
        }
        #[cfg(not(target_os = "macos"))]
        {
            false
        }
    }
}

impl DisplayController for MacDisplayController {
    fn name(&self) -> &'static str {
        "macos-pmset"
    }

    fn is_available(&self) -> bool {
        cfg!(target_os = "macos") && command_exists("pmset")
    }

    fn sleep_displays(&self) -> Result<()> {
        let status = Command::new("pmset").arg("displaysleepnow").status()?;
        if !status.success() {
            bail!("pmset displaysleepnow exited with {status}");
        }
        Ok(())
    }

    fn wake_displays(&self) -> bool {
        if !Self::display_is_asleep() {
            return true;
        }
        if command_exists("caffeinate") {
            return Command::new("caffeinate")
                .args(["-u", "-t", "1"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
        }
        false
    }

    fn is_asleep(&self) -> Option<bool> {
        Some(Self::display_is_asleep())
    }
}

pub struct MacScreenLocker;

#[cfg(target_os = "macos")]
const LOGIN_FRAMEWORK_PATH: &str =
    "/System/Library/PrivateFrameworks/login.framework/Versions/Current/login";

#[cfg(target_os = "macos")]
fn resolve_sac_lock_symbol() -> Option<(*mut libc::c_void, extern "C" fn())> {
    use std::ffi::CString;
    let path = CString::new(LOGIN_FRAMEWORK_PATH).ok()?;
    let sym_name = CString::new("SACLockScreenImmediate").ok()?;
    // SAFETY: `dlopen` and `dlsym` resolve Apple's `void SACLockScreenImmediate(void)`
    // symbol from the dyld shared cache without requiring Accessibility permissions.
    unsafe {
        let handle = libc::dlopen(path.as_ptr(), libc::RTLD_LAZY);
        if handle.is_null() {
            return None;
        }
        let sym = libc::dlsym(handle, sym_name.as_ptr());
        if sym.is_null() {
            libc::dlclose(handle);
            return None;
        }
        let func: extern "C" fn() = std::mem::transmute(sym);
        Some((handle, func))
    }
}

#[cfg(target_os = "macos")]
fn lock_via_login_framework() -> bool {
    let Some((handle, lock_fn)) = resolve_sac_lock_symbol() else {
        return false;
    };
    lock_fn();
    // SAFETY: `handle` was returned by `dlopen` in `resolve_sac_lock_symbol`.
    unsafe {
        libc::dlclose(handle);
    }
    true
}

#[cfg(not(target_os = "macos"))]
fn lock_via_login_framework() -> bool {
    false
}

impl ScreenLocker for MacScreenLocker {
    fn name(&self) -> &'static str {
        "macos-lock"
    }

    fn is_available(&self) -> bool {
        cfg!(target_os = "macos")
    }

    fn lock(&self) -> bool {
        // 1. Native instant lock via Apple's login.framework (works without
        //    macOS Accessibility permissions in Rex, Ghostty, Kitty, tmux, etc.).
        if lock_via_login_framework() {
            return true;
        }
        // 2. Fallback: Ctrl+Cmd+Q via System Events (requires Accessibility permission).
        let ok = Command::new("osascript")
            .args([
                "-e",
                r#"tell application "System Events" to keystroke "q" using {control down, command down}"#,
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if ok {
            return true;
        }
        // 3. Legacy macOS fallback: CGSession.
        let cgsession = Path::new(
            "/System/Library/CoreServices/Menu Extras/User.menu/Contents/Resources/CGSession",
        );
        if is_executable(cgsession) {
            return Command::new(cgsession)
                .arg("-suspend")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
        }
        false
    }
}

pub struct MacFocusTracker;

impl FocusTracker for MacFocusTracker {
    fn name(&self) -> &'static str {
        "macos-osascript"
    }

    fn is_available(&self) -> bool {
        cfg!(target_os = "macos") && command_exists("osascript")
    }

    fn active_window_id(&self) -> Option<String> {
        let out = Command::new("osascript")
            .args([
                "-e",
                r#"tell application "System Events" to get name of first process whose frontmost is true"#,
            ])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let name = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if name.is_empty() {
            None
        } else {
            Some(name)
        }
    }
}

pub struct MacKeystrokeFontController {
    zoomed: bool,
}

impl Default for MacKeystrokeFontController {
    fn default() -> Self {
        Self::new()
    }
}

impl MacKeystrokeFontController {
    pub fn new() -> Self {
        Self { zoomed: false }
    }
}

impl FontController for MacKeystrokeFontController {
    fn name(&self) -> &'static str {
        "macos-keystroke"
    }

    fn is_available(&self) -> bool {
        cfg!(target_os = "macos") && command_exists("osascript")
    }

    fn apply(&mut self, spec: FontSizeSpec) -> bool {
        let delta: i32 = match spec {
            FontSizeSpec::Delta(d) => i32::from(d),
            FontSizeSpec::Absolute(sz) => i32::from(sz) - get_base_font_size(),
        };
        if delta == 0 {
            return true;
        }
        let steps = delta.unsigned_abs();
        let key = if delta < 0 { "-" } else { "=" };
        let script = format!(
            "tell application \"System Events\"\n  keystroke \"0\" using {{command down}}\n  repeat {steps} times\n    keystroke \"{key}\" using {{command down}}\n  end repeat\nend tell"
        );
        let ok = Command::new("osascript")
            .args(["-e", &script])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if ok {
            self.zoomed = true;
            thread::sleep(Duration::from_millis(80));
        }
        ok
    }

    fn reset(&mut self) {
        if !self.zoomed {
            return;
        }
        self.zoomed = false;
        let _ = Command::new("osascript")
            .args([
                "-e",
                r#"tell application "System Events" to keystroke "0" using {command down}"#,
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn resolves_native_sac_lock_symbol() {
        let resolved = resolve_sac_lock_symbol();
        assert!(resolved.is_some(), "expected SACLockScreenImmediate symbol");
        if let Some((handle, _)) = resolved {
            unsafe {
                libc::dlclose(handle);
            }
        }
    }
}
