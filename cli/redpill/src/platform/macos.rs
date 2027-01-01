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
    fn CGWindowListCopyWindowInfo(option: u32, relative_to_window: u32) -> *const libc::c_void;
    static kCGWindowLayer: *const libc::c_void;
    static kCGWindowNumber: *const libc::c_void;
    static kCGWindowOwnerPID: *const libc::c_void;
    static kCGWindowAlpha: *const libc::c_void;
}

#[cfg(target_os = "macos")]
#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFArrayGetCount(the_array: *const libc::c_void) -> isize;
    fn CFArrayGetValueAtIndex(the_array: *const libc::c_void, idx: isize) -> *const libc::c_void;
    fn CFDictionaryGetValue(
        the_dict: *const libc::c_void,
        key: *const libc::c_void,
    ) -> *const libc::c_void;
    fn CFNumberGetValue(
        number: *const libc::c_void,
        the_type: isize,
        value_ptr: *mut libc::c_void,
    ) -> bool;
    fn CFRelease(cf: *const libc::c_void);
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

    fn is_available(&self) -> bool {
        cfg!(target_os = "macos") && command_exists("caffeinate")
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
type SacLockFn = unsafe extern "C" fn() -> libc::c_int;

#[cfg(target_os = "macos")]
fn resolve_sac_lock_symbol() -> Option<(*mut libc::c_void, SacLockFn)> {
    use std::ffi::CString;
    let path = CString::new(LOGIN_FRAMEWORK_PATH).ok()?;
    let sym_name = CString::new("SACLockScreenImmediate").ok()?;
    // SAFETY: `dlopen` and `dlsym` resolve Apple's `int SACLockScreenImmediate(void)`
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
        let func: SacLockFn = std::mem::transmute(sym);
        Some((handle, func))
    }
}

#[cfg(target_os = "macos")]
pub fn has_native_sac_lock() -> bool {
    let Some((handle, _)) = resolve_sac_lock_symbol() else {
        return false;
    };
    // SAFETY: `handle` was returned by `dlopen` in `resolve_sac_lock_symbol`.
    unsafe {
        libc::dlclose(handle);
    }
    true
}

#[cfg(not(target_os = "macos"))]
pub fn has_native_sac_lock() -> bool {
    false
}

#[cfg(target_os = "macos")]
fn lock_via_login_framework() -> bool {
    let Some((handle, lock_fn)) = resolve_sac_lock_symbol() else {
        return false;
    };
    // SAFETY: `lock_fn` is valid while `handle` remains open; returns 0 on success.
    let status = unsafe { lock_fn() };
    // SAFETY: `handle` was returned by `dlopen` in `resolve_sac_lock_symbol`.
    unsafe {
        libc::dlclose(handle);
    }
    status == 0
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

#[cfg(target_os = "macos")]
fn cf_dict_i64(dict: *const libc::c_void, key: *const libc::c_void) -> Option<i64> {
    const K_CF_NUMBER_SINT64_TYPE: isize = 4;
    // SAFETY: `dict` is a valid CFDictionaryRef and `key` is a valid CFStringRef constant.
    unsafe {
        let num = CFDictionaryGetValue(dict, key);
        if num.is_null() {
            return None;
        }
        let mut val: i64 = 0;
        if CFNumberGetValue(num, K_CF_NUMBER_SINT64_TYPE, (&mut val as *mut i64).cast()) {
            Some(val)
        } else {
            None
        }
    }
}

#[cfg(target_os = "macos")]
fn cf_dict_f64(dict: *const libc::c_void, key: *const libc::c_void) -> Option<f64> {
    const K_CF_NUMBER_FLOAT64_TYPE: isize = 6;
    // SAFETY: `dict` is a valid CFDictionaryRef and `key` is a valid CFStringRef constant.
    unsafe {
        let num = CFDictionaryGetValue(dict, key);
        if num.is_null() {
            return None;
        }
        let mut val: f64 = 0.0;
        if CFNumberGetValue(num, K_CF_NUMBER_FLOAT64_TYPE, (&mut val as *mut f64).cast()) {
            Some(val)
        } else {
            None
        }
    }
}

/// Query the live WindowServer frontmost normal-layer (`layer == 0`) window ID
/// and owner PID via CoreGraphics. Requires zero macOS permissions (no
/// Accessibility, Automation, or Screen Recording), works from background
/// threads without an `NSRunLoop`, and distinguishes windows of the same app.
#[cfg(target_os = "macos")]
fn frontmost_window_via_coregraphics() -> Option<String> {
    const K_CG_WINDOW_LIST_OPTION_ON_SCREEN_ONLY: u32 = 1 << 0;
    const K_CG_WINDOW_LIST_EXCLUDE_DESKTOP_ELEMENTS: u32 = 1 << 4;
    const K_CG_NULL_WINDOW_ID: u32 = 0;

    // SAFETY: CoreGraphics/CoreFoundation C APIs; `array` is released before returning.
    unsafe {
        let array = CGWindowListCopyWindowInfo(
            K_CG_WINDOW_LIST_OPTION_ON_SCREEN_ONLY | K_CG_WINDOW_LIST_EXCLUDE_DESKTOP_ELEMENTS,
            K_CG_NULL_WINDOW_ID,
        );
        if array.is_null() {
            return None;
        }
        let count = CFArrayGetCount(array);
        let mut result = None;
        for idx in 0..count {
            let dict = CFArrayGetValueAtIndex(array, idx);
            if dict.is_null() {
                continue;
            }
            if cf_dict_i64(dict, kCGWindowLayer) != Some(0) {
                continue;
            }
            if cf_dict_f64(dict, kCGWindowAlpha).is_some_and(|a| a <= 0.0) {
                continue;
            }
            if let (Some(pid), Some(wid)) = (
                cf_dict_i64(dict, kCGWindowOwnerPID),
                cf_dict_i64(dict, kCGWindowNumber),
            ) {
                result = Some(format!("{pid}:{wid}"));
                break;
            }
        }
        CFRelease(array);
        result
    }
}

#[cfg(not(target_os = "macos"))]
fn frontmost_window_via_coregraphics() -> Option<String> {
    None
}

pub fn has_coregraphics_focus() -> bool {
    frontmost_window_via_coregraphics().is_some()
}

impl FocusTracker for MacFocusTracker {
    fn name(&self) -> &'static str {
        "macos-coregraphics"
    }

    fn is_available(&self) -> bool {
        cfg!(target_os = "macos")
    }

    fn active_window_id(&self) -> Option<String> {
        if let Some(id) = frontmost_window_via_coregraphics() {
            return Some(id);
        }
        if !command_exists("osascript") {
            return None;
        }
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

    #[test]
    fn coregraphics_frontmost_window_query_does_not_crash() {
        // In a GUI session this returns `Some("<pid>:<wid>")`; in headless CI it may be `None`.
        if let Some(id) = frontmost_window_via_coregraphics() {
            assert!(id.contains(':'), "expected pid:wid format, got {id}");
        }
    }
}
