//! `redpill doctor` — read-only diagnostics for OS, terminal, compositor,
//! permissions, and self-update compatibility.

use crate::cli::{version_line, InvokedAs};
use crate::platform::{
    self, display_controller_chain, focus_tracker_adapters, font_controller_adapters,
    screen_locker_adapters, sleep_inhibitor_adapters,
};
use crate::theme::{default_theme_source, has_japanese_font_support};
use crate::update::ALIASES;
use std::io::{self, IsTerminal};
use std::path::Path;
use std::process::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Ok,
    Warn,
    Error,
}

impl Severity {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Warn => "warn",
            Self::Error => "error",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub severity: Severity,
    pub label: String,
    pub detail: Option<String>,
}

impl Check {
    pub fn ok(label: impl Into<String>) -> Self {
        Self {
            severity: Severity::Ok,
            label: label.into(),
            detail: None,
        }
    }

    pub fn ok_with(label: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            severity: Severity::Ok,
            label: label.into(),
            detail: Some(detail.into()),
        }
    }

    pub fn warn(label: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            severity: Severity::Warn,
            label: label.into(),
            detail: Some(detail.into()),
        }
    }

    pub fn err(label: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            severity: Severity::Error,
            label: label.into(),
            detail: Some(detail.into()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    pub title: String,
    pub checks: Vec<Check>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DoctorReport {
    pub version: String,
    pub os: &'static str,
    pub arch: &'static str,
    pub sections: Vec<Section>,
}

impl DoctorReport {
    pub fn counts(&self) -> (usize, usize, usize) {
        let mut ok = 0;
        let mut warn = 0;
        let mut err = 0;
        for sec in &self.sections {
            for check in &sec.checks {
                match check.severity {
                    Severity::Ok => ok += 1,
                    Severity::Warn => warn += 1,
                    Severity::Error => err += 1,
                }
            }
        }
        (ok, warn, err)
    }

    pub fn has_errors(&self) -> bool {
        self.counts().2 > 0
    }

    pub fn render_human(&self, use_color: bool) -> String {
        let mut out = String::new();
        out.push_str(&format!(
            "{} doctor ({}/{})\n",
            self.version, self.os, self.arch
        ));

        for sec in &self.sections {
            out.push('\n');
            out.push_str(&sec.title);
            out.push('\n');
            for check in &sec.checks {
                let badge = match (check.severity, use_color) {
                    (Severity::Ok, true) => "\x1b[32m[ok]\x1b[0m   ",
                    (Severity::Warn, true) => "\x1b[33m[warn]\x1b[0m ",
                    (Severity::Error, true) => "\x1b[31m[err]\x1b[0m  ",
                    (Severity::Ok, false) => "[ok]   ",
                    (Severity::Warn, false) => "[warn] ",
                    (Severity::Error, false) => "[err]  ",
                };
                out.push_str("  ");
                out.push_str(badge);
                out.push_str(&check.label);
                out.push('\n');
                if let Some(detail) = &check.detail {
                    out.push_str("         ");
                    out.push_str(detail);
                    out.push('\n');
                }
            }
        }

        let (ok, warn, err) = self.counts();
        out.push('\n');
        out.push_str(&format!("Summary: {ok} ok, {warn} warn, {err} error(s)\n"));
        out
    }

    pub fn render_json(&self) -> String {
        let (ok, warn, err) = self.counts();
        let sections: Vec<serde_json::Value> = self
            .sections
            .iter()
            .map(|sec| {
                let checks: Vec<serde_json::Value> = sec
                    .checks
                    .iter()
                    .map(|c| {
                        serde_json::json!({
                            "severity": c.severity.as_str(),
                            "label": c.label,
                            "detail": c.detail,
                        })
                    })
                    .collect();
                serde_json::json!({
                    "title": sec.title,
                    "checks": checks,
                })
            })
            .collect();
        let payload = serde_json::json!({
            "version": self.version,
            "os": self.os,
            "arch": self.arch,
            "summary": {
                "ok": ok,
                "warn": warn,
                "error": err,
            },
            "sections": sections,
        });
        serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".into())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DoctorOptions {
    pub json: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DoctorCommand {
    Help,
    Run(DoctorOptions),
}

pub fn parse_doctor(argv: &[String]) -> Option<Result<DoctorCommand, String>> {
    match argv.get(1).map(String::as_str) {
        Some("doctor") => Some(parse_doctor_flags(&argv[2..])),
        _ => None,
    }
}

fn parse_doctor_flags(args: &[String]) -> Result<DoctorCommand, String> {
    let mut json = false;
    for arg in args {
        match arg.as_str() {
            "-h" | "--help" | "help" => return Ok(DoctorCommand::Help),
            "--json" => json = true,
            other => return Err(format!("unknown doctor option: {other}")),
        }
    }
    Ok(DoctorCommand::Run(DoctorOptions { json }))
}

pub fn help_text(invoked: InvokedAs) -> String {
    let name = invoked.as_str();
    format!(
        "usage: {name} doctor [--json]\n\n\
         Inspect OS, terminal, sleep-inhibitor, display-control, screen-lock,\n\
         font-resize, and self-update compatibility on this machine.\n\
         Exits non-zero if a required capability (such as sleep inhibition) is missing.\n\n\
         OPTIONS:\n  \
           --json      Output diagnostic report as JSON\n  \
           -h, --help  Show this help message and exit"
    )
}

pub fn run_doctor(invoked: InvokedAs, opts: DoctorOptions) -> i32 {
    let report = collect_report(invoked);
    if opts.json {
        println!("{}", report.render_json());
    } else {
        let use_color = io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none();
        print!("{}", report.render_human(use_color));
    }
    if report.has_errors() {
        1
    } else {
        0
    }
}

pub fn collect_report(invoked: InvokedAs) -> DoctorReport {
    DoctorReport {
        version: version_line(invoked),
        os: std::env::consts::OS,
        arch: std::env::consts::ARCH,
        sections: vec![
            check_terminal_and_theme(),
            check_sleep_inhibition(),
            check_display_control(),
            check_lock_and_focus(),
            check_font_resizing(),
            check_self_update_and_install(),
        ],
    }
}

fn non_empty_env(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn check_terminal_and_theme() -> Section {
    let mut checks = Vec::new();

    let term = non_empty_env("TERM").unwrap_or_else(|| "unset".into());
    let term_program = non_empty_env("TERM_PROGRAM");
    let in_tmux = non_empty_env("TMUX").is_some();
    let in_rex = non_empty_env("REX_BLOCK").is_some();
    let in_ghostty = platform::ghostty::is_ghostty();
    let in_kitty = non_empty_env("KITTY_WINDOW_ID").is_some();

    let mut env_parts = vec![format!("TERM={term}")];
    if let Some(tp) = term_program {
        env_parts.push(format!("TERM_PROGRAM={tp}"));
    }
    if in_rex {
        env_parts.push("rex=yes".into());
    }
    if in_ghostty {
        env_parts.push("ghostty=yes".into());
    }
    if in_kitty {
        env_parts.push("kitty=yes".into());
    }
    if in_tmux {
        env_parts.push("tmux=yes".into());
    }

    if io::stdout().is_terminal() {
        checks.push(Check::ok_with(
            "Interactive TTY detected",
            env_parts.join(", "),
        ));
    } else {
        checks.push(Check::warn(
            "stdout is not a TTY",
            format!(
                "{} — Matrix rain requires an interactive terminal (`redpill <cmd>` and `doctor` still work)",
                env_parts.join(", ")
            ),
        ));
    }

    let (color, source) = default_theme_source();
    match source {
        Some(path) => checks.push(Check::ok_with(
            format!("Theme default color: {color}"),
            format!("loaded from {}", path.display()),
        )),
        None => checks.push(Check::ok_with(
            format!("Theme default color: {color}"),
            "no ~/.dotfiles/themes/current/{redpill,matrix-nap} file; using built-in default",
        )),
    }

    if has_japanese_font_support() {
        let how = if cfg!(target_os = "macos") {
            "macOS built-in Hiragino/Apple SD Gothic Neo half-width katakana"
        } else {
            "fc-list found font covering U+FF66"
        };
        checks.push(Check::ok_with("Japanese katakana rain supported", how));
    } else {
        checks.push(Check::warn(
            "Japanese katakana font not detected (will auto-fallback to ASCII)",
            "Install a font covering U+FF66 (half-width katakana) and fontconfig (`fc-list`), or pass `--ascii`",
        ));
    }

    Section {
        title: "Terminal & Theme".into(),
        checks,
    }
}

fn check_sleep_inhibition() -> Section {
    let adapters = sleep_inhibitor_adapters();
    let available: Vec<&'static str> = adapters
        .iter()
        .filter(|a| a.is_available())
        .map(|a| a.name())
        .collect();

    let mut checks = Vec::new();
    if available.is_empty() {
        let hint = if cfg!(target_os = "macos") {
            "macOS `caffeinate` was not found on PATH (expected /usr/bin/caffeinate)"
        } else {
            "No sleep inhibitor found (checked systemd-inhibit, omarchy-toggle-idle, hyprctl). Non-systemd Linux and BSD currently lack an inhibitor backend."
        };
        checks.push(Check::err("No sleep inhibitor available", hint));
    } else {
        checks.push(Check::ok_with(
            format!("Sleep inhibitors ready: {}", available.join(", ")),
            "Required by Matrix mode, `powernap`, and `redpill <command>`",
        ));
    }

    Section {
        title: "Sleep Inhibition".into(),
        checks,
    }
}

fn check_display_control() -> Section {
    let chain = display_controller_chain();
    let statuses = chain.adapter_statuses();
    let available: Vec<&'static str> = statuses
        .iter()
        .filter_map(|&(name, avail)| avail.then_some(name))
        .collect();

    let mut checks = Vec::new();
    if available.is_empty() {
        let hint = if cfg!(target_os = "macos") {
            "`pmset` was not found on PATH; `powernap` / `--blank` cannot sleep displays"
        } else {
            "No supported Linux display backend found (checked Omarchy and Hyprland DPMS). Matrix mode and `redpill <cmd>` still work; `powernap` / `--blank` is unavailable on X11/GNOME/KDE/Sway."
        };
        checks.push(Check::warn(
            "Display-off mode (`powernap` / `--blank`) unavailable",
            hint,
        ));
    } else {
        checks.push(Check::ok_with(
            format!("Display-off backends ready: {}", available.join(", ")),
            "Supports `powernap` and `redpill --blank`",
        ));
        if cfg!(target_os = "linux") && !available.contains(&"hyprland-dpms") {
            checks.push(Check::warn(
                "Display wake polling unavailable without `hyprctl`",
                "`powernap` can blank displays via Omarchy, but relies on duration or Ctrl+C to exit",
            ));
        }
    }

    Section {
        title: "Display Control (powernap / --blank)".into(),
        checks,
    }
}

fn check_lock_and_focus() -> Section {
    let mut checks = Vec::new();

    if cfg!(target_os = "macos") {
        if platform::macos::has_native_sac_lock() {
            checks.push(Check::ok_with(
                "Screen locker ready: macOS native SACLockScreenImmediate",
                "Uses login.framework directly — zero Accessibility permissions required",
            ));
        } else {
            checks.push(Check::warn(
                "Native macOS lock symbol unavailable; falling back to System Events / CGSession",
                "Fallback `osascript` Ctrl+Cmd+Q requires macOS Accessibility permission for your terminal",
            ));
        }
    } else {
        let lockers = screen_locker_adapters();
        let avail: Vec<&'static str> = lockers
            .iter()
            .filter(|l| l.is_available())
            .map(|l| l.name())
            .collect();
        if avail.is_empty() {
            checks.push(Check::warn(
                "No screen locker found for `--lock`",
                "Install one of: swaylock, omarchy-system-lock, loginctl (systemd), or xdg-screensaver",
            ));
        } else {
            checks.push(Check::ok_with(
                format!("Screen locker ready: {} (first match)", avail[0]),
                format!("detected lockers: {}", avail.join(", ")),
            ));
        }
    }

    // Focus tracking for `--lock`
    if cfg!(target_os = "macos") {
        if platform::macos::has_coregraphics_focus() {
            checks.push(Check::ok_with(
                "OS focus tracker ready: macOS CoreGraphics (CGWindowListCopyWindowInfo)",
                "Zero permissions required; distinguishes individual windows of the same app",
            ));
        } else {
            checks.push(Check::warn(
                "CoreGraphics frontmost window query returned no active window",
                "Expected in headless/SSH sessions; `--lock` falls back to terminal focus events and osascript",
            ));
        }
    } else {
        let trackers = focus_tracker_adapters();
        let avail: Vec<&'static str> = trackers
            .iter()
            .filter(|t| t.is_available())
            .map(|t| t.name())
            .collect();
        if avail.is_empty() {
            checks.push(Check::warn(
                "No OS-level focus tracker found (checked hyprctl, xdotool)",
                "`--lock` will rely on terminal CSI ? 1004 h focus events only",
            ));
        } else {
            checks.push(Check::ok(format!("OS focus tracker ready: {}", avail[0])));
        }
    }

    // Check tmux focus-events when running inside tmux.
    if non_empty_env("TMUX").is_some() && platform::command_exists("tmux") {
        match Command::new("tmux")
            .args(["show-options", "-gqv", "focus-events"])
            .output()
        {
            Ok(out) if out.status.success() => {
                let val = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if val == "on" {
                    checks.push(Check::ok("tmux `focus-events` is on"));
                } else {
                    checks.push(Check::warn(
                        format!("tmux `focus-events` is `{}`", if val.is_empty() { "off" } else { &val }),
                        "Set `set -g focus-events on` in tmux.conf for instant terminal focus-loss events with `--lock`",
                    ));
                }
            }
            _ => {}
        }
    }

    Section {
        title: "Screen Lock & Focus Tracking (--lock)".into(),
        checks,
    }
}

fn check_font_resizing() -> Section {
    let mut checks = Vec::new();
    let adapters = font_controller_adapters();
    let selected = adapters.iter().find(|a| a.is_available());

    match selected {
        Some(adapter) => match adapter.name() {
            "rex-cli" => match platform::rex::probe_client_status() {
                platform::rex::RexClientProbe::Ready(client_id) => {
                    checks.push(Check::ok_with(
                        "Font resize adapter: rex-cli (native view zoom)",
                        format!("target client {client_id}; zero OS permissions, safe reset after --lock"),
                    ));
                }
                platform::rex::RexClientProbe::AmbiguousOrDisconnected => {
                    checks.push(Check::warn(
                        "Font resize adapter: rex-cli (client not uniquely identified)",
                        "Multiple or zero Rex apps are connected to this session; set `REX_CLIENT=<label|id>` for `--font-size`",
                    ));
                }
                platform::rex::RexClientProbe::CliMissing
                | platform::rex::RexClientProbe::NotInRex => {
                    checks.push(Check::warn(
                        "Font resize adapter: rex-cli unavailable",
                        "Ensure `rex` is on PATH and `REX_BLOCK` is set",
                    ));
                }
            },
            "macos-ghostty" => {
                checks.push(Check::ok_with(
                    "Font resize adapter: macos-ghostty (native AppleScript action)",
                    "Uses one-time Ghostty Automation permission (no Accessibility needed); safe reset after --lock",
                ));
            }
            "macos-keystroke" => {
                checks.push(Check::warn(
                    "Font resize adapter: macos-keystroke fallback (Cmd+0/+/- via System Events)",
                    "Requires macOS Accessibility permission for your terminal; skips reset on --lock focus loss. Native zero-Accessibility support is built in for Rex and Ghostty.",
                ));
            }
            "wayland-wtype" => {
                checks.push(Check::warn(
                    "Font resize adapter: wayland-wtype fallback (Ctrl+0/+/-)",
                    "Sends synthetic keystrokes; skips reset on --lock focus loss",
                ));
            }
            other => {
                checks.push(Check::ok(format!("Font resize adapter: {other}")));
            }
        },
        None => {
            checks.push(Check::warn(
                "No `--font-size` adapter available for this terminal/environment",
                "Optional: Matrix mode works normally, but `--font-size` will be a no-op (supported natively in Rex, macOS Ghostty, or via wtype/osascript)",
            ));
        }
    }

    Section {
        title: "Font Resizing (--font-size)".into(),
        checks,
    }
}

fn linux_is_musl() -> bool {
    if !cfg!(target_os = "linux") {
        return false;
    }
    if let Ok(out) = Command::new("ldd").arg("--version").output() {
        let combined = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        let lower = combined.to_ascii_lowercase();
        if lower.contains("musl") {
            return true;
        }
        if lower.contains("gnu libc") || lower.contains("gnu c library") || lower.contains("glibc")
        {
            return false;
        }
    }
    Path::new("/lib/ld-musl-x86_64.so.1").exists()
        || Path::new("/lib/ld-musl-aarch64.so.1").exists()
}

fn check_self_update_and_install() -> Section {
    let mut checks = Vec::new();

    match cli_update::host_triple() {
        Ok(triple) => {
            if linux_is_musl() {
                checks.push(Check::warn(
                    format!("Self-update target {triple} (musl libc detected)"),
                    "Pre-built GitHub Releases target glibc; build from source with Cargo on musl hosts",
                ));
            } else {
                checks.push(Check::ok_with(
                    format!("Self-update target supported: {triple}"),
                    "Pre-built releases available via `redpill update`",
                ));
            }
        }
        Err(err) => {
            checks.push(Check::warn(
                "No pre-built GitHub Release for this OS/arch",
                format!("{err} — build from source with Cargo"),
            ));
        }
    }

    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let missing: Vec<&str> = ALIASES
                .iter()
                .copied()
                .filter(|alias| !dir.join(alias).exists())
                .collect();
            if missing.is_empty() {
                checks.push(Check::ok_with(
                    format!("Compatibility aliases present: {}", ALIASES.join(", ")),
                    format!("installed alongside {}", exe.display()),
                ));
            } else {
                checks.push(Check::warn(
                    format!("Missing compatibility alias(es): {}", missing.join(", ")),
                    format!(
                        "Expected in {} (run `install.sh` or `redpill update --force` to recreate)",
                        dir.display()
                    ),
                ));
            }
        }
    }

    Section {
        title: "Self-Update & Installation".into(),
        checks,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_doctor_subcommand_and_flags() {
        assert_eq!(
            parse_doctor(&["redpill".into(), "doctor".into()])
                .unwrap()
                .unwrap(),
            DoctorCommand::Run(DoctorOptions { json: false })
        );
        assert_eq!(
            parse_doctor(&["matrix-nap".into(), "doctor".into(), "--json".into()])
                .unwrap()
                .unwrap(),
            DoctorCommand::Run(DoctorOptions { json: true })
        );
        assert_eq!(
            parse_doctor(&["redpill".into(), "doctor".into(), "--help".into()])
                .unwrap()
                .unwrap(),
            DoctorCommand::Help
        );
        assert!(
            parse_doctor(&["redpill".into(), "doctor".into(), "--bogus".into()])
                .unwrap()
                .is_err()
        );
        assert!(parse_doctor(&["redpill".into(), "--help".into(), "doctor".into()]).is_none());
        assert!(parse_doctor(&["redpill".into(), "--".into(), "doctor".into()]).is_none());
    }

    #[test]
    fn renders_human_and_valid_json_reports() {
        let report = DoctorReport {
            version: "redpill 0.2.0 (test)".into(),
            os: "macos",
            arch: "aarch64",
            sections: vec![Section {
                title: "Sleep Inhibition".into(),
                checks: vec![
                    Check::ok("Sleep inhibitors ready: macos-caffeinate"),
                    Check::warn("Optional warning", "Try this fix"),
                ],
            }],
        };
        assert_eq!(report.counts(), (1, 1, 0));
        assert!(!report.has_errors());

        let human = report.render_human(false);
        assert!(human.contains("[ok]   Sleep inhibitors ready: macos-caffeinate"));
        assert!(human.contains("[warn] Optional warning"));
        assert!(human.contains("Summary: 1 ok, 1 warn, 0 error(s)"));

        let json: serde_json::Value = serde_json::from_str(&report.render_json()).unwrap();
        assert_eq!(json["summary"]["ok"], 1);
        assert_eq!(json["summary"]["warn"], 1);
        assert_eq!(json["summary"]["error"], 0);
    }
}
