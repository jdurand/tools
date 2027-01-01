//! Omarchy desktop adapters: `omarchy-toggle-idle`, `omarchy-brightness-*` /
//! `omarchy-system-wake`, and `omarchy-system-lock`.

use crate::platform::{
    command_exists, DisplayController, InhibitMode, ScreenLocker, SleepInhibitor,
};
use anyhow::{bail, Result};
use std::process::{Command, Stdio};
use std::time::Duration;

pub struct OmarchyInhibitor {
    toggled: bool,
}

impl Default for OmarchyInhibitor {
    fn default() -> Self {
        Self::new()
    }
}

impl OmarchyInhibitor {
    pub fn new() -> Self {
        Self { toggled: false }
    }
}

impl SleepInhibitor for OmarchyInhibitor {
    fn name(&self) -> &'static str {
        "omarchy-idle"
    }

    fn is_available(&self) -> bool {
        command_exists("omarchy-toggle-idle")
    }

    fn start(&mut self, _mode: InhibitMode, _duration: Option<Duration>, _reason: &str) -> bool {
        if !command_exists("omarchy-toggle-idle") {
            return false;
        }
        let already_enabled = Command::new("omarchy-toggle-idle")
            .arg("status")
            .output()
            .ok()
            .map(|out| {
                let s = String::from_utf8_lossy(&out.stdout);
                s.contains("\"enabled\":true") || s.contains("\"enabled\": true")
            })
            .unwrap_or(false);
        if already_enabled {
            return false;
        }
        let ok = Command::new("omarchy-toggle-idle")
            .arg("stay-awake")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if ok {
            self.toggled = true;
            return true;
        }
        false
    }

    fn stop(&mut self) {
        if self.toggled {
            let _ = Command::new("omarchy-toggle-idle")
                .arg("allow-idle")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            self.toggled = false;
        }
    }
}

pub struct OmarchyDisplayController;

impl DisplayController for OmarchyDisplayController {
    fn name(&self) -> &'static str {
        "omarchy-display"
    }

    fn is_available(&self) -> bool {
        command_exists("omarchy-brightness-display") || command_exists("omarchy-system-wake")
    }

    fn sleep_displays(&self) -> Result<()> {
        if command_exists("omarchy-brightness-keyboard") {
            let _ = Command::new("omarchy-brightness-keyboard")
                .arg("off")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        if command_exists("omarchy-brightness-display") {
            let ok = Command::new("omarchy-brightness-display")
                .arg("off")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            if ok {
                return Ok(());
            }
        }
        bail!("omarchy-brightness-display off failed or unavailable")
    }

    fn wake_displays(&self) -> bool {
        if command_exists("omarchy-system-wake") {
            let ok = Command::new("omarchy-system-wake")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            if ok {
                return true;
            }
        }
        let mut woke = false;
        if command_exists("omarchy-brightness-display") {
            woke = Command::new("omarchy-brightness-display")
                .arg("on")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
        }
        if command_exists("omarchy-brightness-keyboard") {
            let _ = Command::new("omarchy-brightness-keyboard")
                .arg("restore")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        woke
    }

    fn is_asleep(&self) -> Option<bool> {
        // Delegate DPMS sleep queries to HyprlandDisplayController in the chain.
        None
    }
}

pub struct OmarchyScreenLocker;

impl ScreenLocker for OmarchyScreenLocker {
    fn name(&self) -> &'static str {
        "omarchy-lock"
    }

    fn is_available(&self) -> bool {
        command_exists("omarchy-system-lock")
    }

    fn lock(&self) -> bool {
        Command::new("omarchy-system-lock")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }
}
