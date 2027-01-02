//! Hyprland Wayland compositor adapters: `+noidle` window tagging, DPMS display
//! control & monitor sleep queries, and active window class focus tracking.

use crate::platform::{
    command_exists, DisplayController, FocusTracker, InhibitMode, SleepInhibitor,
};
use anyhow::{bail, Result};
use std::process::{Command, Stdio};
use std::time::Duration;

fn hypr_tag_window(addr: &str, tag: &str) -> bool {
    let lua_dispatch =
        format!("hl.dsp.window.tag({{ window = \"address:{addr}\", tag = \"{tag}\" }})");
    let ok = Command::new("hyprctl")
        .args(["dispatch", &lua_dispatch])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if ok {
        return true;
    }
    Command::new("hyprctl")
        .args(["dispatch", "tagwindow", tag, &format!("address:{addr}")])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Extract Hyprland window address if it does not already carry the `noidle` tag.
pub fn parse_untagged_address(json: &str) -> Option<String> {
    let val: serde_json::Value = serde_json::from_str(json).ok()?;
    if let Some(tags) = val.get("tags").and_then(|t| t.as_array()) {
        if tags.iter().any(|t| t.as_str() == Some("noidle")) {
            return None;
        }
    }
    let addr = val.get("address")?.as_str()?.trim();
    if addr.is_empty() {
        None
    } else {
        Some(addr.to_string())
    }
}

/// Extract the active Hyprland window's unique `address` (preferred over `class`
/// so two windows of the same terminal app are distinguishable).
pub fn parse_active_address(json: &str) -> Option<String> {
    let val: serde_json::Value = serde_json::from_str(json).ok()?;
    let addr = val.get("address")?.as_str()?.trim();
    if addr.is_empty() {
        None
    } else {
        Some(addr.to_string())
    }
}

/// Returns `true` when at least one enabled monitor exists and any enabled
/// monitor reports `dpmsStatus == false`.
pub fn parse_monitors_asleep(json: &str) -> bool {
    let Ok(serde_json::Value::Array(monitors)) = serde_json::from_str(json) else {
        return false;
    };
    let mut enabled_count = 0usize;
    let mut any_dpms_off = false;
    for mon in monitors {
        let disabled = mon
            .get("disabled")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if disabled {
            continue;
        }
        enabled_count += 1;
        if mon.get("dpmsStatus").and_then(|v| v.as_bool()) == Some(false) {
            any_dpms_off = true;
        }
    }
    enabled_count > 0 && any_dpms_off
}

pub struct HyprlandInhibitor {
    win_addr: Option<String>,
}

impl Default for HyprlandInhibitor {
    fn default() -> Self {
        Self::new()
    }
}

impl HyprlandInhibitor {
    pub fn new() -> Self {
        Self { win_addr: None }
    }
}

impl SleepInhibitor for HyprlandInhibitor {
    fn name(&self) -> &'static str {
        "hyprland-noidle"
    }

    fn is_available(&self) -> bool {
        command_exists("hyprctl")
    }

    fn start(&mut self, _mode: InhibitMode, _duration: Option<Duration>, _reason: &str) -> bool {
        if !command_exists("hyprctl") {
            return false;
        }
        let Ok(out) = Command::new("hyprctl")
            .args(["activewindow", "-j"])
            .output()
        else {
            return false;
        };
        if !out.status.success() {
            return false;
        }
        if let Some(addr) = parse_untagged_address(&String::from_utf8_lossy(&out.stdout)) {
            if hypr_tag_window(&addr, "+noidle") {
                self.win_addr = Some(addr);
                return true;
            }
        }
        false
    }

    fn stop(&mut self) {
        if let Some(addr) = self.win_addr.take() {
            let _ = hypr_tag_window(&addr, "-noidle");
        }
    }
}

pub struct HyprlandDisplayController;

impl DisplayController for HyprlandDisplayController {
    fn name(&self) -> &'static str {
        "hyprland-dpms"
    }

    fn is_available(&self) -> bool {
        command_exists("hyprctl")
    }

    fn sleep_displays(&self) -> Result<()> {
        let ok = Command::new("hyprctl")
            .args(["dispatch", r#"hl.dsp.dpms({ action = "disable" })"#])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
            || Command::new("hyprctl")
                .args(["dispatch", "dpms", "off"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
        if ok {
            Ok(())
        } else {
            bail!("hyprctl dpms off failed")
        }
    }

    fn wake_displays(&self) -> bool {
        let ok = Command::new("hyprctl")
            .args(["dispatch", r#"hl.dsp.dpms({ action = "enable" })"#])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if ok {
            return true;
        }
        Command::new("hyprctl")
            .args(["dispatch", "dpms", "on"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }

    fn is_asleep(&self) -> Option<bool> {
        let out = Command::new("hyprctl")
            .args(["monitors", "-j"])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        Some(parse_monitors_asleep(&String::from_utf8_lossy(&out.stdout)))
    }
}

pub struct HyprlandFocusTracker;

impl FocusTracker for HyprlandFocusTracker {
    fn name(&self) -> &'static str {
        "hyprland-activewindow"
    }

    fn is_available(&self) -> bool {
        command_exists("hyprctl")
    }

    fn active_window_id(&self) -> Option<String> {
        let out = Command::new("hyprctl")
            .args(["activewindow", "-j"])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        parse_active_address(&String::from_utf8_lossy(&out.stdout))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hypr_address_and_monitors() {
        let json =
            r#"{"address": "0x55a1b2c3", "class": "com.mitchellh.ghostty", "tags": ["foo"]}"#;
        assert_eq!(parse_untagged_address(json).as_deref(), Some("0x55a1b2c3"));
        assert_eq!(parse_active_address(json).as_deref(), Some("0x55a1b2c3"));

        let already = r#"{"address": "0x55a1b2c3", "tags": ["noidle"]}"#;
        assert_eq!(parse_untagged_address(already), None);

        let asleep = r#"[
            {"name": "eDP-1", "disabled": false, "dpmsStatus": false},
            {"name": "DP-1", "disabled": true, "dpmsStatus": true}
        ]"#;
        assert!(parse_monitors_asleep(asleep));

        let awake = r#"[{"name": "eDP-1", "disabled": false, "dpmsStatus": true}]"#;
        assert!(!parse_monitors_asleep(awake));
    }
}
