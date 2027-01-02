//! Generic Linux adapters: systemd-inhibit, swaylock/loginctl/xdg-screensaver,
//! xdotool focus tracking, and Wayland wtype font zoom.

use crate::font_size::{get_base_font_size, FontSizeSpec};
use crate::platform::{
    command_exists, is_executable, FocusTracker, FontController, InhibitMode, ScreenLocker,
    SleepInhibitor,
};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::Duration;

pub struct SystemdInhibitor {
    child: Option<Child>,
}

impl Default for SystemdInhibitor {
    fn default() -> Self {
        Self::new()
    }
}

impl SystemdInhibitor {
    pub fn new() -> Self {
        Self { child: None }
    }

    fn resolve_binary() -> Option<&'static str> {
        // Prefer /usr/bin/systemd-inhibit so Linuxbrew's systemd/dbus doesn't shadow it.
        if is_executable(Path::new("/usr/bin/systemd-inhibit")) {
            Some("/usr/bin/systemd-inhibit")
        } else if command_exists("systemd-inhibit") {
            Some("systemd-inhibit")
        } else {
            None
        }
    }
}

impl SleepInhibitor for SystemdInhibitor {
    fn name(&self) -> &'static str {
        "linux-systemd-inhibit"
    }

    fn is_available(&self) -> bool {
        Self::resolve_binary().is_some()
    }

    fn start(&mut self, _mode: InhibitMode, duration: Option<Duration>, reason: &str) -> bool {
        let Some(bin) = Self::resolve_binary() else {
            return false;
        };
        let mut cmd = Command::new(bin);
        cmd.arg("--what=idle:sleep").arg(format!("--why={reason}"));
        if let Some(dur) = duration {
            cmd.arg("sleep").arg(dur.as_secs().to_string());
        } else {
            cmd.arg("tail").arg("-f").arg("/dev/null");
        }
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            // Isolate systemd-inhibit from terminal-generated Ctrl+C (SIGINT) sent
            // to the foreground process group when wrapping interactive commands.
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

pub struct SwaylockLocker;

impl ScreenLocker for SwaylockLocker {
    fn name(&self) -> &'static str {
        "linux-swaylock"
    }

    fn is_available(&self) -> bool {
        command_exists("swaylock")
    }

    fn lock(&self) -> bool {
        Command::new("swaylock")
            .args(["-f", "-c", "2f2f2f"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }
}

pub struct LoginctlLocker;

impl ScreenLocker for LoginctlLocker {
    fn name(&self) -> &'static str {
        "linux-loginctl"
    }

    fn is_available(&self) -> bool {
        command_exists("loginctl")
    }

    fn lock(&self) -> bool {
        Command::new("loginctl")
            .arg("lock-session")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }
}

pub struct XdgScreensaverLocker;

impl ScreenLocker for XdgScreensaverLocker {
    fn name(&self) -> &'static str {
        "linux-xdg-screensaver"
    }

    fn is_available(&self) -> bool {
        command_exists("xdg-screensaver")
    }

    fn lock(&self) -> bool {
        Command::new("xdg-screensaver")
            .arg("lock")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }
}

pub struct XdotoolFocusTracker;

impl FocusTracker for XdotoolFocusTracker {
    fn name(&self) -> &'static str {
        "linux-xdotool"
    }

    fn is_available(&self) -> bool {
        command_exists("xdotool")
    }

    fn active_window_id(&self) -> Option<String> {
        let out = Command::new("xdotool")
            .arg("getactivewindow")
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let id = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if id.is_empty() {
            None
        } else {
            Some(id)
        }
    }
}

pub struct WaylandWtypeFontController {
    zoomed: bool,
}

impl Default for WaylandWtypeFontController {
    fn default() -> Self {
        Self::new()
    }
}

impl WaylandWtypeFontController {
    pub fn new() -> Self {
        Self { zoomed: false }
    }
}

impl FontController for WaylandWtypeFontController {
    fn name(&self) -> &'static str {
        "wayland-wtype"
    }

    fn is_available(&self) -> bool {
        command_exists("wtype")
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
        let key = if delta < 0 { "minus" } else { "equal" };
        let mut args: Vec<&str> = vec!["-M", "ctrl", "-k", "0"];
        for _ in 0..steps {
            args.push("-k");
            args.push(key);
        }
        args.push("-m");
        args.push("ctrl");
        let ok = Command::new("wtype")
            .args(&args)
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
        let _ = Command::new("wtype")
            .args(["-M", "ctrl", "-k", "0", "-m", "ctrl"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}
