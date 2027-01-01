//! Rex terminal adapter for native zero-permission font resizing via the `rex` CLI.
//!
//! Uses `client.font.reset` / `client.font.increase` / `client.font.decrease`
//! against the connected Rex app client for the current `REX_BLOCK`, so font
//! changes are temporary (never mutating saved Rex Settings), require zero
//! macOS Accessibility/Automation permissions, and reset cleanly even after
//! `--lock` moves focus away.

use crate::font_size::FontSizeSpec;
use crate::platform::{command_exists, FontController};
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

fn current_rex_block() -> Option<String> {
    std::env::var("REX_BLOCK")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Extract the target connected Rex app client ID from `rex client ls --json`.
///
/// If exactly one connected `app` client exists, returns it. When multiple
/// clients are attached (e.g. local desktop app + remote Tailscale iPad),
/// prefers the unique local `unix`-transport app client if one exists.
pub fn parse_single_app_client_id(json: &str) -> Option<String> {
    let val: serde_json::Value = serde_json::from_str(json).ok()?;
    let clients = val.get("clients")?.as_array()?;
    let mut all_apps = Vec::new();
    let mut local_apps = Vec::new();
    for client in clients {
        let kind = client
            .get("info")
            .and_then(|i| i.get("kind"))
            .and_then(|k| k.as_str());
        let state = client.get("connection_state").and_then(|s| s.as_str());
        let id = client
            .get("client_id")
            .and_then(|c| c.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let transport = client
            .get("principal")
            .and_then(|p| p.get("transport"))
            .and_then(|t| t.as_str());
        if kind == Some("app") && state == Some("connected") {
            if let Some(id) = id {
                all_apps.push(id.to_string());
                if transport == Some("unix") {
                    local_apps.push(id.to_string());
                }
            }
        }
    }
    if all_apps.len() == 1 {
        all_apps.pop()
    } else if local_apps.len() == 1 {
        local_apps.pop()
    } else {
        None
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RexClientProbe {
    Ready(String),
    NotInRex,
    CliMissing,
    AmbiguousOrDisconnected,
}

/// Non-mutating check of whether Rex font control can target a single Rex app client.
pub fn probe_client_status() -> RexClientProbe {
    let Some(block) = current_rex_block() else {
        return RexClientProbe::NotInRex;
    };
    if !command_exists("rex") {
        return RexClientProbe::CliMissing;
    }
    match resolve_rex_client(&block) {
        Some(client_id) => RexClientProbe::Ready(client_id),
        None => RexClientProbe::AmbiguousOrDisconnected,
    }
}

fn resolve_rex_client(block: &str) -> Option<String> {
    if let Ok(explicit) = std::env::var("REX_CLIENT") {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    let out = Command::new("rex")
        .args(["--autostart=false", "client", "ls", "-s", block, "--json"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    parse_single_app_client_id(&String::from_utf8_lossy(&out.stdout))
}

fn get_rex_base_font_size() -> i32 {
    if cfg!(target_os = "macos") {
        if let Ok(out) = Command::new("defaults")
            .args([
                "read",
                "com.superlogical.rex",
                "Workspace.terminalFontPointSize",
            ])
            .output()
        {
            if out.status.success() {
                let raw = String::from_utf8_lossy(&out.stdout);
                if let Ok(sz) = raw.trim().parse::<f64>() {
                    if sz > 0.0 {
                        return sz.round() as i32;
                    }
                }
            }
        }
    }
    15
}

fn rex_do_client_action(client_id: &str, block: &str, action: &str) -> bool {
    Command::new("rex")
        .args([
            "--autostart=false",
            "-C",
            client_id,
            "do",
            action,
            "-s",
            block,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

pub struct RexFontController {
    active_target: Option<(String, String)>,
}

impl Default for RexFontController {
    fn default() -> Self {
        Self::new()
    }
}

impl RexFontController {
    pub fn new() -> Self {
        Self {
            active_target: None,
        }
    }
}

impl FontController for RexFontController {
    fn name(&self) -> &'static str {
        "rex-cli"
    }

    fn is_available(&self) -> bool {
        command_exists("rex") && current_rex_block().is_some()
    }

    fn supports_unfocused_reset(&self) -> bool {
        true
    }

    fn apply(&mut self, spec: FontSizeSpec) -> bool {
        let delta: i32 = match spec {
            FontSizeSpec::Delta(d) => i32::from(d),
            FontSizeSpec::Absolute(sz) => i32::from(sz) - get_rex_base_font_size(),
        };
        if delta == 0 {
            return true;
        }
        let Some(block) = current_rex_block() else {
            return false;
        };
        let Some(client_id) = resolve_rex_client(&block) else {
            eprintln!(
                "redpill: could not identify a single Rex client (set REX_CLIENT to select one)"
            );
            return false;
        };
        if !rex_do_client_action(&client_id, &block, "client.font.reset") {
            eprintln!("redpill: could not reset Rex font size before zooming");
            return false;
        }
        let action = if delta < 0 {
            "client.font.decrease"
        } else {
            "client.font.increase"
        };
        for step in 0..delta.unsigned_abs() {
            if !rex_do_client_action(&client_id, &block, action) {
                if step > 0 {
                    let _ = rex_do_client_action(&client_id, &block, "client.font.reset");
                }
                eprintln!("redpill: could not adjust Rex font size");
                return false;
            }
        }
        self.active_target = Some((client_id, block));
        thread::sleep(Duration::from_millis(80));
        true
    }

    fn reset(&mut self) {
        if let Some((client_id, block)) = self.active_target.take() {
            if !rex_do_client_action(&client_id, &block, "client.font.reset") {
                eprintln!("redpill: could not reset Rex font size");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_single_connected_app_client() {
        let json = r#"{
            "clients": [
                {
                    "client_id": "client:01a2",
                    "info": { "kind": "app" },
                    "connection_state": "connected"
                },
                {
                    "client_id": "client:02b3",
                    "info": { "kind": "cli" },
                    "connection_state": "connected"
                }
            ]
        }"#;
        assert_eq!(
            parse_single_app_client_id(json).as_deref(),
            Some("client:01a2")
        );

        // Prefers the single local unix-transport app when a remote client is also connected.
        let local_and_remote = r#"{
            "clients": [
                {
                    "client_id": "c-mac",
                    "info": { "kind": "app" },
                    "principal": { "transport": "unix" },
                    "connection_state": "connected"
                },
                {
                    "client_id": "c-ipad",
                    "info": { "kind": "app" },
                    "principal": { "transport": "tailscale" },
                    "connection_state": "connected"
                }
            ]
        }"#;
        assert_eq!(
            parse_single_app_client_id(local_and_remote).as_deref(),
            Some("c-mac")
        );

        // Still ambiguous when two remote (or two local) app clients are connected.
        let two_apps = r#"{
            "clients": [
                { "client_id": "c1", "info": { "kind": "app" }, "connection_state": "connected" },
                { "client_id": "c2", "info": { "kind": "app" }, "connection_state": "connected" }
            ]
        }"#;
        assert_eq!(parse_single_app_client_id(two_apps), None);
    }
}
