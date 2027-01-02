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

#[derive(Debug, Clone, PartialEq, Eq)]
enum RexActionResult {
    Ok,
    Failed(String),
}

impl RexActionResult {
    /// Rex disables "Reset Font Size" when the terminal is already at default
    /// zoom (0 offset), returning `"Reset Font Size" isn't available here right now`.
    fn is_unavailable(&self) -> bool {
        match self {
            Self::Ok => false,
            Self::Failed(msg) => {
                let lower = msg.to_ascii_lowercase();
                lower.contains("isn't available") || lower.contains("not available")
            }
        }
    }
}

fn rex_do_client_action(client_id: &str, block: &str, action: &str) -> RexActionResult {
    match Command::new("rex")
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
        .output()
    {
        Ok(out) if out.status.success() => RexActionResult::Ok,
        Ok(out) => {
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
            let msg = if stderr.is_empty() {
                String::from_utf8_lossy(&out.stdout).trim().to_string()
            } else {
                stderr
            };
            RexActionResult::Failed(msg)
        }
        Err(err) => RexActionResult::Failed(err.to_string()),
    }
}

fn format_action_error(prefix: &str, detail: &str) -> String {
    if detail.is_empty() {
        prefix.to_string()
    } else {
        format!("{prefix}: {detail}")
    }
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

    fn apply_delta_with<F>(
        &mut self,
        client_id: String,
        block: String,
        delta: i32,
        mut run_action: F,
    ) -> Result<(), String>
    where
        F: FnMut(&str, &str, &str) -> RexActionResult,
    {
        if delta == 0 {
            return Ok(());
        }
        match run_action(&client_id, &block, "client.font.reset") {
            RexActionResult::Ok => {}
            res if res.is_unavailable() => {
                // Already at default zoom (0 offset); Rex disables "Reset Font Size".
            }
            RexActionResult::Failed(msg) => {
                return Err(format_action_error(
                    "redpill: could not reset Rex font size before zooming",
                    &msg,
                ));
            }
        }
        let action = if delta < 0 {
            "client.font.decrease"
        } else {
            "client.font.increase"
        };
        for step in 0..delta.unsigned_abs() {
            if let RexActionResult::Failed(msg) = run_action(&client_id, &block, action) {
                if step > 0 {
                    let _ = run_action(&client_id, &block, "client.font.reset");
                }
                return Err(format_action_error(
                    "redpill: could not adjust Rex font size",
                    &msg,
                ));
            }
        }
        self.active_target = Some((client_id, block));
        Ok(())
    }

    fn reset_with<F>(&mut self, mut run_action: F) -> Result<(), String>
    where
        F: FnMut(&str, &str, &str) -> RexActionResult,
    {
        if let Some((client_id, block)) = self.active_target.take() {
            match run_action(&client_id, &block, "client.font.reset") {
                RexActionResult::Ok => {}
                res if res.is_unavailable() => {
                    // Already reset (e.g. user pressed Cmd+0 manually).
                }
                RexActionResult::Failed(msg) => {
                    return Err(format_action_error(
                        "redpill: could not reset Rex font size",
                        &msg,
                    ));
                }
            }
        }
        Ok(())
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
        match self.apply_delta_with(client_id, block, delta, rex_do_client_action) {
            Ok(()) => {
                thread::sleep(Duration::from_millis(80));
                true
            }
            Err(err) => {
                eprintln!("{err}");
                false
            }
        }
    }

    fn reset(&mut self) {
        if let Err(err) = self.reset_with(rex_do_client_action) {
            eprintln!("{err}");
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

    #[test]
    fn apply_proceeds_when_initial_reset_is_unavailable_at_default_zoom() {
        let mut ctrl = RexFontController::new();
        let mut zoom = 0i32;
        let mut actions = Vec::new();

        let res = ctrl.apply_delta_with("c-mac".into(), "block:1".into(), -3, |_, _, action| {
            actions.push(action.to_string());
            match action {
                "client.font.reset" => {
                    if zoom == 0 {
                        RexActionResult::Failed(
                            r#"Error: "Reset Font Size" isn't available here right now."#.into(),
                        )
                    } else {
                        zoom = 0;
                        RexActionResult::Ok
                    }
                }
                "client.font.decrease" => {
                    zoom -= 1;
                    RexActionResult::Ok
                }
                "client.font.increase" => {
                    zoom += 1;
                    RexActionResult::Ok
                }
                other => RexActionResult::Failed(format!("unexpected action {other}")),
            }
        });

        assert_eq!(res, Ok(()));
        assert_eq!(zoom, -3);
        assert_eq!(
            actions,
            vec![
                "client.font.reset",
                "client.font.decrease",
                "client.font.decrease",
                "client.font.decrease",
            ]
        );
        assert_eq!(ctrl.active_target, Some(("c-mac".into(), "block:1".into())));

        let reset_res = ctrl.reset_with(|_, _, action| {
            actions.push(action.to_string());
            assert_eq!(action, "client.font.reset");
            zoom = 0;
            RexActionResult::Ok
        });
        assert_eq!(reset_res, Ok(()));
        assert_eq!(zoom, 0);
        assert_eq!(ctrl.active_target, None);
    }

    #[test]
    fn apply_aborts_on_real_reset_error_such_as_remote_control_disabled() {
        let mut ctrl = RexFontController::new();
        let mut actions = Vec::new();

        let res = ctrl.apply_delta_with("c-mac".into(), "block:1".into(), -2, |_, _, action| {
            actions.push(action.to_string());
            RexActionResult::Failed("Error: Remote Control is off".into())
        });

        assert!(res.is_err());
        assert!(res.unwrap_err().contains("Remote Control is off"));
        assert_eq!(actions, vec!["client.font.reset"]);
        assert_eq!(ctrl.active_target, None);
    }

    #[test]
    fn apply_rolls_back_on_partial_zoom_failure() {
        let mut ctrl = RexFontController::new();
        let mut actions = Vec::new();
        let mut steps = 0usize;

        let res = ctrl.apply_delta_with("c-mac".into(), "block:1".into(), 3, |_, _, action| {
            actions.push(action.to_string());
            match action {
                "client.font.reset" => RexActionResult::Ok,
                "client.font.increase" => {
                    steps += 1;
                    if steps == 2 {
                        RexActionResult::Failed("client disconnected".into())
                    } else {
                        RexActionResult::Ok
                    }
                }
                _ => RexActionResult::Ok,
            }
        });

        assert!(res.is_err());
        assert!(res.unwrap_err().contains("client disconnected"));
        assert_eq!(
            actions,
            vec![
                "client.font.reset",
                "client.font.increase",
                "client.font.increase",
                "client.font.reset",
            ]
        );
        assert_eq!(ctrl.active_target, None);
    }

    #[test]
    fn reset_ignores_already_reset_unavailable_error() {
        let mut ctrl = RexFontController {
            active_target: Some(("c-mac".into(), "block:1".into())),
        };
        let res = ctrl.reset_with(|_, _, _| {
            RexActionResult::Failed(
                r#"Error: "Reset Font Size" isn't available here right now."#.into(),
            )
        });
        assert_eq!(res, Ok(()));
        assert_eq!(ctrl.active_target, None);
    }
}
