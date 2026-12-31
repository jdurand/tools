use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result};

use crate::config::Config;
use crate::core::command::command_exists;
use crate::core::rex_handoff::resolve_rex_binary;
use crate::setup::{
    append_include_if_missing, default_rex_config_path, default_tmux_config_path, helper_dir,
    render_rex_lua, render_tmux_conf, rex_include_block, tmux_include_block, DEFAULT_REX_KEY,
    DEFAULT_TMUX_KEY, REX_MARKER, TMUX_MARKER,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Auto,
    Rex,
    Tmux,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DoctorCommand {
    Help,
    Doctor(DoctorOptions),
    Repair(RepairOptions),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DoctorOptions {
    pub target: Target,
    pub config_path: Option<PathBuf>,
    pub rex_bin: Option<String>,
    pub tmux_bin: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepairOptions {
    pub target: Target,
    pub key: Option<String>,
    pub key_none: bool,
    pub floating_pane: Option<bool>,
    pub module_only: bool,
    pub dry_run: bool,
    pub reload: bool,
    pub config_path: Option<PathBuf>,
    pub mux_bin: Option<String>,
    pub rex_bin: Option<String>,
    pub tmux_bin: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Severity {
    Ok,
    Warn,
    Error,
}

#[derive(Debug, Clone)]
struct Check {
    severity: Severity,
    label: String,
    detail: Option<String>,
    repairable: bool,
}

impl Check {
    fn ok(label: impl Into<String>) -> Self {
        Self {
            severity: Severity::Ok,
            label: label.into(),
            detail: None,
            repairable: false,
        }
    }

    fn warn(label: impl Into<String>, detail: impl Into<String>, repairable: bool) -> Self {
        Self {
            severity: Severity::Warn,
            label: label.into(),
            detail: Some(detail.into()),
            repairable,
        }
    }

    fn err(label: impl Into<String>, detail: impl Into<String>, repairable: bool) -> Self {
        Self {
            severity: Severity::Error,
            label: label.into(),
            detail: Some(detail.into()),
            repairable,
        }
    }
}

pub fn help_text() -> &'static str {
    "\
Usage:
  mux doctor [rex|tmux] [--config <path>]
  mux repair [rex|tmux] [--key <key>|none] [--floating-pane|--display-popup]
                        [--module-only] [--dry-run] [--config <path>] [--no-reload]

Commands:
  doctor   Inspect mux config, Rex helper/init.lua/live server state, and tmux
           helper/tmux.conf wiring. Exits non-zero when errors are found.
  repair   Fix broken or missing Rex and/or tmux helper files, missing config
           includes, stale binary paths, and unloaded Rex configs, then re-verify.

Options:
  --key <key>|none    Override keybinding when adding a missing include
  --floating-pane     Switch tmux helper to floating `new-pane`
  --display-popup     Switch tmux helper to stock `display-popup`
  --module-only       Only repair files under ~/.config/tmux-session-manager/; do not edit init.lua / tmux.conf
  --dry-run           Show what `mux repair` would fix without modifying files
  --config <path>     Override target Rex init.lua or tmux.conf path
  --bin <path>        Override mux-session-manager binary path written into helpers
  --no-reload         Skip reloading Rex / tmux after repair"
}

pub fn parse_command(argv: &[String]) -> Option<Result<DoctorCommand, String>> {
    match argv.get(1).map(String::as_str) {
        Some("doctor") => Some(parse_doctor_args(&argv[2..])),
        Some("repair") => Some(parse_repair_args(&argv[2..])),
        _ => None,
    }
}

fn next_value(args: &[String], index: &mut usize, flag: &str) -> Result<String, String> {
    *index += 1;
    args.get(*index)
        .cloned()
        .ok_or_else(|| format!("missing value for {flag}"))
}

fn parse_doctor_args(args: &[String]) -> Result<DoctorCommand, String> {
    let mut target = Target::Auto;
    let mut config_path = None;
    let mut rex_bin = None;
    let mut tmux_bin = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" | "help" => return Ok(DoctorCommand::Help),
            "rex" if target == Target::Auto => target = Target::Rex,
            "tmux" if target == Target::Auto => target = Target::Tmux,
            "--config" => config_path = Some(PathBuf::from(next_value(args, &mut i, "--config")?)),
            "--rex-bin" => rex_bin = Some(next_value(args, &mut i, "--rex-bin")?),
            "--tmux-bin" => tmux_bin = Some(next_value(args, &mut i, "--tmux-bin")?),
            other => return Err(format!("unknown argument '{other}' for `mux doctor`")),
        }
        i += 1;
    }

    Ok(DoctorCommand::Doctor(DoctorOptions {
        target,
        config_path,
        rex_bin: rex_bin.filter(|value| !value.trim().is_empty()),
        tmux_bin: tmux_bin.filter(|value| !value.trim().is_empty()),
    }))
}

fn parse_repair_args(args: &[String]) -> Result<DoctorCommand, String> {
    let mut target = Target::Auto;
    let mut key = None;
    let mut key_none = false;
    let mut floating_pane = None;
    let mut module_only = false;
    let mut dry_run = false;
    let mut reload = true;
    let mut config_path = None;
    let mut mux_bin = None;
    let mut rex_bin = None;
    let mut tmux_bin = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" | "help" => return Ok(DoctorCommand::Help),
            "rex" if target == Target::Auto => target = Target::Rex,
            "tmux" if target == Target::Auto => target = Target::Tmux,
            "--key" => {
                let value = next_value(args, &mut i, "--key")?;
                let trimmed = value.trim();
                if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("none") {
                    key = None;
                    key_none = true;
                } else {
                    key = Some(trimmed.to_string());
                    key_none = false;
                }
            }
            "--floating-pane" => floating_pane = Some(true),
            "--display-popup" => floating_pane = Some(false),
            "--module-only" => module_only = true,
            "--dry-run" => dry_run = true,
            "--no-reload" => reload = false,
            "--config" => config_path = Some(PathBuf::from(next_value(args, &mut i, "--config")?)),
            "--bin" => mux_bin = Some(next_value(args, &mut i, "--bin")?),
            "--rex-bin" => rex_bin = Some(next_value(args, &mut i, "--rex-bin")?),
            "--tmux-bin" => tmux_bin = Some(next_value(args, &mut i, "--tmux-bin")?),
            other => return Err(format!("unknown argument '{other}' for `mux repair`")),
        }
        i += 1;
    }

    Ok(DoctorCommand::Repair(RepairOptions {
        target,
        key,
        key_none,
        floating_pane,
        module_only,
        dry_run,
        reload,
        config_path,
        mux_bin: mux_bin.filter(|value| !value.trim().is_empty()),
        rex_bin: rex_bin.filter(|value| !value.trim().is_empty()),
        tmux_bin: tmux_bin.filter(|value| !value.trim().is_empty()),
    }))
}

pub fn run_command(command: DoctorCommand) -> Result<i32> {
    match command {
        DoctorCommand::Help => {
            println!("{}", help_text());
            Ok(0)
        }
        DoctorCommand::Doctor(opts) => Ok(run_doctor(&opts)),
        DoctorCommand::Repair(opts) => run_repair(&opts),
    }
}

fn targets_to_check(
    requested: Target,
    rex_bin: Option<&str>,
    tmux_bin: Option<&str>,
    config_path: Option<&Path>,
) -> (bool, bool) {
    match requested {
        Target::Rex => (true, false),
        Target::Tmux => (false, true),
        Target::Auto => {
            let helper = helper_dir().ok();
            let rex_helper_exists = helper
                .as_ref()
                .is_some_and(|dir| dir.join("rex.lua").exists());
            let rex_rc_exists = config_path
                .map(Path::to_path_buf)
                .or_else(|| default_rex_config_path().ok())
                .is_some_and(|path| path.exists());
            let rex_available = rex_executable_available(rex_bin);
            let check_rex = rex_helper_exists || rex_rc_exists || rex_available;

            let tmux_helper_exists = helper
                .as_ref()
                .is_some_and(|dir| dir.join("tmux.conf").exists());
            let tmux_rc_exists = default_tmux_config_path()
                .ok()
                .is_some_and(|path| path.exists());
            let tmux_available = tmux_bin
                .map(|bin| Path::new(bin).exists() || command_exists(bin))
                .unwrap_or_else(|| command_exists("tmux"));
            let check_tmux = tmux_helper_exists || tmux_rc_exists || tmux_available;

            (check_rex, check_tmux)
        }
    }
}

fn rex_executable_available(override_bin: Option<&str>) -> bool {
    let bin = resolve_rex_binary(override_bin);
    if bin.contains('/') {
        Path::new(&bin).exists()
    } else {
        command_exists(&bin)
    }
}

fn check_common() -> Vec<Check> {
    let mut checks = Vec::new();
    match Config::get_config_path() {
        Ok(primary) => {
            if primary.exists() {
                match fs::read_to_string(&primary)
                    .map_err(anyhow::Error::from)
                    .and_then(|raw| serde_json::from_str::<Config>(&raw).map_err(Into::into))
                {
                    Ok(_) => checks.push(Check::ok(format!("config valid: {}", primary.display()))),
                    Err(err) => checks.push(Check::err(
                        format!("invalid config JSON: {}", primary.display()),
                        err.to_string(),
                        false,
                    )),
                }
                if let Some(platform) =
                    dirs::config_dir().map(|dir| dir.join("tmux-session-manager/config.json"))
                {
                    if platform != primary && platform.exists() {
                        checks.push(Check::warn(
                            format!("duplicate legacy config exists: {}", platform.display()),
                            format!("{} takes precedence", primary.display()),
                            false,
                        ));
                    }
                }
            } else {
                checks.push(Check::ok(format!(
                    "config: using defaults ({} not created yet)",
                    primary.display()
                )));
            }
        }
        Err(err) => checks.push(Check::err(
            "config directory unavailable",
            err.to_string(),
            false,
        )),
    }
    checks
}

fn extract_configured_lua_bin(text: &str) -> Option<&str> {
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("local configured = \"") {
            if let Some(path) = rest.strip_suffix('"') {
                if !path.is_empty() {
                    return Some(path);
                }
            }
        }
    }
    None
}

fn rex_helper_issues(helper_path: &Path) -> Vec<Check> {
    if !helper_path.exists() {
        return vec![Check::err(
            format!("Rex helper missing: {}", helper_path.display()),
            "run `mux repair rex` (or `mux setup rex`)",
            true,
        )];
    }
    let Ok(text) = fs::read_to_string(helper_path) else {
        return vec![Check::err(
            format!("Rex helper unreadable: {}", helper_path.display()),
            "run `mux repair rex`",
            true,
        )];
    };
    let mut checks = Vec::new();
    let has_action = text.contains("mux_session_manager")
        && text.contains("MUX_REX_HANDOFF = \"osc-title\"")
        && text.contains("rex-handoff")
        && !text.contains("rex.exec.session");
    if has_action {
        checks.push(Check::ok(format!(
            "Rex helper valid: {}",
            helper_path.display()
        )));
    } else {
        checks.push(Check::err(
            format!("Rex helper outdated or corrupted: {}", helper_path.display()),
            "missing current osc-title handoff or uses unsupported rex.exec.session; run `mux repair rex`",
            true,
        ));
    }
    if let Some(configured) = extract_configured_lua_bin(&text) {
        if !Path::new(configured).exists() {
            checks.push(Check::err(
                format!("Rex helper references missing binary: {configured}"),
                "run `mux repair rex` to refresh the binary path",
                true,
            ));
        }
    }
    checks
}

fn check_rex(opts: &DoctorOptions) -> Vec<Check> {
    let mut checks = Vec::new();
    let rex_bin = resolve_rex_binary(opts.rex_bin.as_deref());
    let rex_ok = Command::new(&rex_bin)
        .env_remove("REX_SERVER")
        .arg("version")
        .output()
        .is_ok_and(|out| out.status.success());
    if rex_ok {
        checks.push(Check::ok(format!("Rex binary reachable: {rex_bin}")));
    } else {
        checks.push(Check::err(
            format!("Rex binary not runnable: {rex_bin}"),
            "install Rex or pass --rex-bin <path>",
            false,
        ));
    }

    let helper_path = helper_dir().map(|dir| dir.join("rex.lua"));
    match &helper_path {
        Ok(path) => checks.extend(rex_helper_issues(path)),
        Err(err) => checks.push(Check::err(
            "could not locate mux config directory",
            err.to_string(),
            false,
        )),
    }

    let rc_path = opts
        .config_path
        .clone()
        .or_else(|| default_rex_config_path().ok());
    let mut rc_includes_helper = false;
    match &rc_path {
        Some(path) if path.exists() => match fs::read_to_string(path) {
            Ok(text) => {
                if text.contains(REX_MARKER) || text.contains("tmux-session-manager/rex.lua") {
                    rc_includes_helper = true;
                    checks.push(Check::ok(format!(
                        "Rex init.lua includes mux helper: {}",
                        path.display()
                    )));
                } else {
                    checks.push(Check::err(
                        format!("Rex init.lua does not include mux helper: {}", path.display()),
                        "run `mux repair rex` to append the dofile include",
                        true,
                    ));
                }
                if text.contains("rex.exec.session") {
                    checks.push(Check::err(
                        format!("Rex init.lua contains unsupported `rex.exec.session`: {}", path.display()),
                        "remove the legacy inline snippet and use the mux helper",
                        false,
                    ));
                }
            }
            Err(err) => checks.push(Check::err(
                format!("could not read Rex init.lua: {}", path.display()),
                err.to_string(),
                false,
            )),
        },
        Some(path) => checks.push(Check::err(
            format!("Rex init.lua missing: {}", path.display()),
            "run `mux repair rex` to create it",
            true,
        )),
        None => checks.push(Check::err(
            "could not determine Rex init.lua path",
            "pass --config <path>",
            false,
        )),
    }

    if rex_ok {
        let mut check_cmd = Command::new(&rex_bin);
        check_cmd.env_remove("REX_SERVER").args(["config", "check"]);
        if let Some(path) = &opts.config_path {
            check_cmd.env("REX_CONFIG", path);
        }
        match check_cmd.output() {
            Ok(out) if out.status.success() => {
                checks.push(Check::ok("`rex config check` passed"));
            }
            Ok(out) => {
                let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
                let detail = if !stderr.is_empty() { stderr } else { stdout };
                checks.push(Check::err("`rex config check` failed", detail, false));
            }
            Err(err) => checks.push(Check::err(
                "failed to run `rex config check`",
                err.to_string(),
                false,
            )),
        }

        // Only verify live loaded actions when checking the active Rex config
        // (not a custom --config override file).
        if opts.config_path.is_none() && rc_includes_helper {
            if let Ok(out) = Command::new(&rex_bin)
                .env_remove("REX_SERVER")
                .args(["actions", "--json"])
                .output()
            {
                if out.status.success() {
                    let stdout = String::from_utf8_lossy(&out.stdout);
                    if stdout.contains("\"mux_session_manager\"") {
                        checks.push(Check::ok(
                            "Rex server has `mux_session_manager` action loaded",
                        ));
                    } else {
                        checks.push(Check::err(
                            "Rex server has not loaded `mux_session_manager`",
                            "run `mux repair rex` (or `rex config reload`)",
                            true,
                        ));
                    }
                }
            }
        }
    }

    checks
}

fn extract_tmux_toggle_bin(text: &str) -> Option<&str> {
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('#') || !trimmed.contains(" toggle") {
            continue;
        }
        if let Some(start) = trimmed.find("\"'") {
            let after = &trimmed[start + 2..];
            if let Some(end) = after.find('\'') {
                let candidate = &after[..end];
                if !candidate.is_empty() {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

fn extract_tmux_key_and_mode(helper_path: &Path) -> (Option<String>, Option<bool>) {
    let Ok(text) = fs::read_to_string(helper_path) else {
        return (None, None);
    };
    let mut key = None;
    let mut floating = None;
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("bind-key ") {
            key = rest.split_whitespace().next().map(str::to_string);
            floating = Some(trimmed.contains("--floating-pane"));
            break;
        }
    }
    (key, floating)
}

fn expand_home_vars(path: &str) -> PathBuf {
    if let Some(home) = dirs::home_dir() {
        for prefix in ["~/", "$HOME/", "${HOME}/"] {
            if let Some(rest) = path.strip_prefix(prefix) {
                return home.join(rest);
            }
        }
    }
    PathBuf::from(path)
}

fn tmux_rc_includes_helper(rc_path: &Path) -> Result<bool> {
    let text = fs::read_to_string(rc_path)?;
    if text.contains(TMUX_MARKER) || text.contains("tmux-session-manager/tmux.conf") {
        return Ok(true);
    }
    // Check one level of `source-file` / `source` includes for modular configs.
    let rc_dir = rc_path.parent().unwrap_or_else(|| Path::new("."));
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(cmd) = parts.next() else {
            continue;
        };
        if !matches!(cmd, "source-file" | "source") {
            continue;
        }
        let Some(raw_target) = parts.find(|part| !part.starts_with('-')) else {
            continue;
        };
        let cleaned = raw_target.trim_matches(|ch| ch == '"' || ch == '\'');
        let resolved = if cleaned.starts_with("~/")
            || cleaned.starts_with("$HOME/")
            || cleaned.starts_with("${HOME}/")
            || cleaned.starts_with('/')
        {
            expand_home_vars(cleaned)
        } else {
            rc_dir.join(cleaned)
        };
        if let Ok(nested) = fs::read_to_string(&resolved) {
            if nested.contains(TMUX_MARKER) || nested.contains("tmux-session-manager/tmux.conf") {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn tmux_supports_floating_pane(tmux_bin: &str) -> Option<bool> {
    let out = Command::new(tmux_bin)
        .args(["list-commands", "new-pane"])
        .output()
        .ok()?;
    if !out.status.success() {
        return Some(false);
    }
    let text = String::from_utf8_lossy(&out.stdout);
    Some(text.contains("-X") && text.contains("-Y"))
}

fn check_tmux(opts: &DoctorOptions) -> Vec<Check> {
    let mut checks = Vec::new();
    let tmux_bin = opts.tmux_bin.as_deref().unwrap_or("tmux");
    let tmux_ok = Command::new(tmux_bin)
        .arg("-V")
        .output()
        .is_ok_and(|out| out.status.success());
    if tmux_ok {
        checks.push(Check::ok(format!("tmux binary reachable: {tmux_bin}")));
    } else {
        checks.push(Check::err(
            format!("tmux binary not runnable: {tmux_bin}"),
            "install tmux or pass --tmux-bin <path>",
            false,
        ));
    }

    let helper_path = helper_dir().map(|dir| dir.join("tmux.conf"));
    match &helper_path {
        Ok(path) if path.exists() => match fs::read_to_string(path) {
            Ok(text) => {
                if text.contains("bind-key ") && text.contains(" toggle") {
                    checks.push(Check::ok(format!(
                        "tmux helper valid: {}",
                        path.display()
                    )));
                } else {
                    checks.push(Check::err(
                        format!("tmux helper outdated or corrupted: {}", path.display()),
                        "missing `bind-key ... toggle`; run `mux repair tmux`",
                        true,
                    ));
                }
                if let Some(bin) = extract_tmux_toggle_bin(&text) {
                    if bin.contains('/') && !Path::new(bin).exists() {
                        checks.push(Check::err(
                            format!("tmux helper references missing binary: {bin}"),
                            "run `mux repair tmux` to refresh the binary path",
                            true,
                        ));
                    }
                }
                if text.contains("--floating-pane")
                    && tmux_ok
                    && tmux_supports_floating_pane(tmux_bin) == Some(false)
                {
                    checks.push(Check::warn(
                        "tmux helper uses `--floating-pane`, but installed tmux lacks `new-pane -X/-Y`",
                        "run `mux repair tmux --display-popup` to switch to stock `display-popup`",
                        true,
                    ));
                }
            }
            Err(err) => checks.push(Check::err(
                format!("tmux helper unreadable: {}", path.display()),
                err.to_string(),
                true,
            )),
        },
        Ok(path) => checks.push(Check::err(
            format!("tmux helper missing: {}", path.display()),
            "run `mux repair tmux` (or `mux setup tmux`)",
            true,
        )),
        Err(err) => checks.push(Check::err(
            "could not locate mux config directory",
            err.to_string(),
            false,
        )),
    }

    let rc_path = opts
        .config_path
        .clone()
        .or_else(|| default_tmux_config_path().ok());
    match &rc_path {
        Some(path) if path.exists() => match tmux_rc_includes_helper(path) {
            Ok(true) => checks.push(Check::ok(format!(
                "tmux config sources mux helper: {}",
                path.display()
            ))),
            Ok(false) => checks.push(Check::err(
                format!("tmux config does not source mux helper: {}", path.display()),
                "run `mux repair tmux` to append `source-file`",
                true,
            )),
            Err(err) => checks.push(Check::err(
                format!("could not read tmux config: {}", path.display()),
                err.to_string(),
                false,
            )),
        },
        Some(path) => checks.push(Check::err(
            format!("tmux config missing: {}", path.display()),
            "run `mux repair tmux` to create it",
            true,
        )),
        None => checks.push(Check::err(
            "could not determine tmux config path",
            "pass --config <path>",
            false,
        )),
    }

    checks
}

fn print_section(title: &str, checks: &[Check]) -> (usize, usize, usize) {
    println!("{title}:");
    let mut errors = 0;
    let mut warnings = 0;
    let mut repairable = 0;
    for check in checks {
        let icon = match check.severity {
            Severity::Ok => "\x1b[1;32m✓\x1b[0m",
            Severity::Warn => {
                warnings += 1;
                if check.repairable {
                    repairable += 1;
                }
                "\x1b[1;33m!\x1b[0m"
            }
            Severity::Error => {
                errors += 1;
                if check.repairable {
                    repairable += 1;
                }
                "\x1b[0;31m✗\x1b[0m"
            }
        };
        println!("  {icon} {}", check.label);
        if let Some(detail) = &check.detail {
            println!("    {detail}");
        }
    }
    println!();
    (errors, warnings, repairable)
}

fn run_doctor(opts: &DoctorOptions) -> i32 {
    let (check_rex_flag, check_tmux_flag) = targets_to_check(
        opts.target,
        opts.rex_bin.as_deref(),
        opts.tmux_bin.as_deref(),
        opts.config_path.as_deref(),
    );
    let mut total_errors = 0;
    let mut total_warnings = 0;
    let mut total_repairable = 0;

    let (e, w, r) = print_section("Mux config", &check_common());
    total_errors += e;
    total_warnings += w;
    total_repairable += r;

    if check_rex_flag {
        let (e, w, r) = print_section("Rex setup", &check_rex(opts));
        total_errors += e;
        total_warnings += w;
        total_repairable += r;
    }
    if check_tmux_flag {
        let (e, w, r) = print_section("tmux setup", &check_tmux(opts));
        total_errors += e;
        total_warnings += w;
        total_repairable += r;
    }
    if !check_rex_flag && !check_tmux_flag {
        println!("No Rex or tmux installation detected. Run `mux setup rex` or `mux setup tmux`.");
        return 0;
    }

    if total_errors == 0 && total_warnings == 0 {
        println!("Summary: all checks passed.");
        0
    } else if total_errors == 0 {
        println!("Summary: {total_warnings} warning(s).");
        if total_repairable > 0 {
            println!("Run `mux repair` to fix repairable items.");
        }
        0
    } else {
        println!("Summary: {total_errors} error(s), {total_warnings} warning(s).");
        if total_repairable > 0 {
            println!("Run `mux repair` to fix repairable issues.");
        }
        1
    }
}

fn run_repair(opts: &RepairOptions) -> Result<i32> {
    let doctor_opts = DoctorOptions {
        target: opts.target,
        config_path: opts.config_path.clone(),
        rex_bin: opts.rex_bin.clone(),
        tmux_bin: opts.tmux_bin.clone(),
    };
    let (do_rex, do_tmux) = targets_to_check(
        opts.target,
        opts.rex_bin.as_deref(),
        opts.tmux_bin.as_deref(),
        opts.config_path.as_deref(),
    );

    if !do_rex && !do_tmux {
        println!("No Rex or tmux installation detected. Run `mux setup rex` or `mux setup tmux`.");
        return Ok(0);
    }

    let mut actions_taken = 0usize;

    if do_rex {
        let before = check_rex(&doctor_opts);
        let needs_repair = before.iter().any(|check| check.repairable);
        if needs_repair {
            actions_taken += repair_rex(opts)?;
        }
    }

    if do_tmux {
        let before = check_tmux(&doctor_opts);
        let needs_repair = before.iter().any(|check| check.repairable)
            || opts.floating_pane.is_some()
            || opts.key.is_some();
        if needs_repair {
            actions_taken += repair_tmux(opts)?;
        }
    }

    if actions_taken == 0 {
        println!("Nothing to repair; checking status...");
        println!();
    } else if opts.dry_run {
        println!("Dry run complete ({actions_taken} planned action(s)).");
        return Ok(0);
    } else {
        println!();
        println!("Re-checking after repair:");
        println!();
    }

    Ok(run_doctor(&doctor_opts))
}

fn repair_rex(opts: &RepairOptions) -> Result<usize> {
    let mut actions = 0usize;
    let dir = helper_dir()?;
    let helper_path = dir.join("rex.lua");
    let rendered = render_rex_lua(opts.mux_bin.as_deref());

    let needs_helper = fs::read_to_string(&helper_path).ok().as_deref() != Some(rendered.as_str());
    if needs_helper {
        if opts.dry_run {
            println!("Would write Rex helper: {}", helper_path.display());
        } else {
            fs::create_dir_all(&dir)
                .with_context(|| format!("failed to create {}", dir.display()))?;
            fs::write(&helper_path, &rendered)
                .with_context(|| format!("failed to write {}", helper_path.display()))?;
            println!("Repaired Rex helper: {}", helper_path.display());
        }
        actions += 1;
    }

    if !opts.module_only {
        let rc_path = match &opts.config_path {
            Some(path) => path.clone(),
            None => default_rex_config_path()?,
        };
        let key = if opts.key_none {
            None
        } else {
            Some(opts.key.as_deref().unwrap_or(DEFAULT_REX_KEY))
        };
        let already_included = rc_path.exists()
            && fs::read_to_string(&rc_path)
                .ok()
                .is_some_and(|text| {
                    text.contains(REX_MARKER) || text.contains("tmux-session-manager/rex.lua")
                });
        if !already_included {
            if opts.dry_run {
                println!("Would add mux include to Rex config: {}", rc_path.display());
            } else {
                let block = rex_include_block(&helper_path, key);
                append_include_if_missing(
                    &rc_path,
                    REX_MARKER,
                    "tmux-session-manager/rex.lua",
                    &block,
                )?;
                println!("Added mux include to Rex config: {}", rc_path.display());
            }
            actions += 1;
        }
    }

    if opts.reload {
        let rex_bin = resolve_rex_binary(opts.rex_bin.as_deref());
        if opts.dry_run {
            println!("Would run `{rex_bin} config reload`");
            actions += 1;
        } else if let Ok(status) = Command::new(&rex_bin)
            .env_remove("REX_SERVER")
            .args(["config", "reload"])
            .status()
        {
            if status.success() {
                println!("Reloaded Rex configuration.");
                actions += 1;
            }
        }
    }

    Ok(actions)
}

fn repair_tmux(opts: &RepairOptions) -> Result<usize> {
    let mut actions = 0usize;
    let dir = helper_dir()?;
    let helper_path = dir.join("tmux.conf");
    let (existing_key, existing_floating) = extract_tmux_key_and_mode(&helper_path);

    let key = opts
        .key
        .clone()
        .or(existing_key)
        .unwrap_or_else(|| DEFAULT_TMUX_KEY.to_string());
    let tmux_bin = opts.tmux_bin.as_deref().unwrap_or("tmux");
    let floating_pane = opts.floating_pane.unwrap_or_else(|| {
        let wanted = existing_floating.unwrap_or(false);
        if wanted && tmux_supports_floating_pane(tmux_bin) == Some(false) {
            false
        } else {
            wanted
        }
    });

    let rendered = render_tmux_conf(&key, floating_pane, opts.mux_bin.as_deref());
    let needs_helper = fs::read_to_string(&helper_path).ok().as_deref() != Some(rendered.as_str());
    if needs_helper {
        if opts.dry_run {
            println!("Would write tmux helper: {}", helper_path.display());
        } else {
            fs::create_dir_all(&dir)
                .with_context(|| format!("failed to create {}", dir.display()))?;
            fs::write(&helper_path, &rendered)
                .with_context(|| format!("failed to write {}", helper_path.display()))?;
            println!("Repaired tmux helper: {}", helper_path.display());
        }
        actions += 1;
    }

    let rc_path = match &opts.config_path {
        Some(path) => path.clone(),
        None => default_tmux_config_path()?,
    };
    if !opts.module_only {
        let already_included = rc_path.exists()
            && tmux_rc_includes_helper(&rc_path).unwrap_or(false);
        if !already_included {
            if opts.dry_run {
                println!("Would add source-file to tmux config: {}", rc_path.display());
            } else {
                let block = tmux_include_block(&helper_path);
                append_include_if_missing(
                    &rc_path,
                    TMUX_MARKER,
                    "tmux-session-manager/tmux.conf",
                    &block,
                )?;
                println!("Added source-file to tmux config: {}", rc_path.display());
            }
            actions += 1;
        }
    }

    if opts.reload && std::env::var_os("TMUX").is_some() {
        let target = if opts.module_only {
            &helper_path
        } else {
            &rc_path
        };
        if opts.dry_run {
            println!("Would run `{tmux_bin} source-file {}`", target.display());
            actions += 1;
        } else if let Ok(status) = Command::new(tmux_bin).arg("source-file").arg(target).status() {
            if status.success() {
                println!("Reloaded tmux configuration.");
                actions += 1;
            }
        }
    }

    Ok(actions)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_doctor_and_repair_commands() {
        let doc: Vec<String> = ["mux", "doctor", "rex"]
            .into_iter()
            .map(String::from)
            .collect();
        assert_eq!(
            parse_command(&doc).unwrap().unwrap(),
            DoctorCommand::Doctor(DoctorOptions {
                target: Target::Rex,
                config_path: None,
                rex_bin: None,
                tmux_bin: None,
            })
        );

        let rep: Vec<String> = [
            "mux",
            "repair",
            "tmux",
            "--display-popup",
            "--dry-run",
            "--no-reload",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        assert_eq!(
            parse_command(&rep).unwrap().unwrap(),
            DoctorCommand::Repair(RepairOptions {
                target: Target::Tmux,
                key: None,
                key_none: false,
                floating_pane: Some(false),
                module_only: false,
                dry_run: true,
                reload: false,
                config_path: None,
                mux_bin: None,
                rex_bin: None,
                tmux_bin: None,
            })
        );

        let flag: Vec<String> = ["mux", "--doctor"].into_iter().map(String::from).collect();
        assert!(parse_command(&flag).is_none());
    }

    #[test]
    fn extracts_embedded_binary_paths_from_helpers() {
        let rex_lua = render_rex_lua(Some("/opt/custom/mux-session-manager"));
        assert_eq!(
            extract_configured_lua_bin(&rex_lua),
            Some("/opt/custom/mux-session-manager")
        );

        let tmux_conf = render_tmux_conf("s", true, Some("/opt/custom/mux-session-manager"));
        assert_eq!(
            extract_tmux_toggle_bin(&tmux_conf),
            Some("/opt/custom/mux-session-manager")
        );
    }
}
