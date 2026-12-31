use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{anyhow, Context, Result};

use crate::config::Config;
use crate::core::rex_handoff::resolve_rex_binary;
use crate::core::session::is_floating_session;

pub(crate) const DEFAULT_REX_KEY: &str = "ctrl+a>s";
pub(crate) const DEFAULT_TMUX_KEY: &str = "s";
pub(crate) const REX_MARKER: &str = "-- mux-session-manager";
pub(crate) const TMUX_MARKER: &str = "# mux-session-manager";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SetupCommand {
    Help,
    Rex(RexSetupOptions),
    Tmux(TmuxSetupOptions),
    Toggle(ToggleOptions),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RexSetupOptions {
    pub key: Option<String>,
    pub print_only: bool,
    pub module_only: bool,
    pub config_path: Option<PathBuf>,
    pub reload: bool,
    pub mux_bin: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TmuxSetupOptions {
    pub key: Option<String>,
    pub print_only: bool,
    pub module_only: bool,
    pub config_path: Option<PathBuf>,
    pub floating_pane: bool,
    pub reload: bool,
    pub mux_bin: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToggleOptions {
    pub floating_pane: bool,
    pub tmux_bin: Option<String>,
    pub mux_bin: Option<String>,
    pub pane: Option<String>,
    pub client: Option<String>,
}

pub fn help_text() -> &'static str {
    "\
Usage:
  mux setup rex  [--keybind <key>|none] [--print] [--module-only] [--config <path>] [--no-reload]
  mux setup tmux [--keybind <key>|none] [--floating-pane] [--print] [--module-only] [--config <path>] [--no-reload]
  mux toggle     [--floating-pane]

Commands:
  setup rex    Write ~/.config/tmux-session-manager/rex.lua and include it in Rex's init.lua.
               Registers the `mux_session_manager` action (local + remote switch-back) and
               binds it in init.lua (default: ctrl+a>s; pass `--keybind none` to skip binding).
  setup tmux   Write ~/.config/tmux-session-manager/tmux.conf (defining `@mux-toggle`) and
               source it from tmux.conf with a keybinding (default: `<prefix> s`; pass
               `--keybind none` to skip binding). Uses `display-popup` by default, or floating
               `new-pane` with `--floating-pane`.
  toggle       Toggle the mux popup/floating pane inside the current tmux session.

Options:
  --keybind <key>|none   Shortcut to bind in init.lua / tmux.conf (alias: --key; Rex default: ctrl+a>s, tmux default: s)
  --floating-pane    Use floating `new-pane` instead of `display-popup` (tmux)
  --print            Print the generated helper config to stdout without writing files
  --module-only      Write only the helper under ~/.config/tmux-session-manager/; do not edit init.lua / tmux.conf
  --config <path>    Override target Rex init.lua or tmux.conf path
  --bin <path>       Override mux-session-manager binary path written into generated config
  --no-reload        Skip reloading Rex / tmux after writing config"
}

pub fn parse_command(argv: &[String]) -> Option<Result<SetupCommand, String>> {
    match argv.get(1).map(String::as_str) {
        Some("setup") => Some(parse_setup_args(&argv[2..])),
        Some("toggle") => Some(parse_toggle_args(&argv[2..])),
        _ => None,
    }
}

fn next_value(args: &[String], index: &mut usize, flag: &str) -> Result<String, String> {
    *index += 1;
    args.get(*index)
        .cloned()
        .ok_or_else(|| format!("missing value for {flag}"))
}

fn parse_setup_args(args: &[String]) -> Result<SetupCommand, String> {
    let Some(first) = args.first().map(String::as_str) else {
        return Ok(SetupCommand::Help);
    };
    if matches!(first, "-h" | "--help" | "help") {
        return Ok(SetupCommand::Help);
    }
    match first {
        "rex" => parse_rex_setup(&args[1..]),
        "tmux" => parse_tmux_setup(&args[1..]),
        other => Err(format!(
            "unknown setup target '{other}'; expected 'rex' or 'tmux' (run `mux setup --help`)"
        )),
    }
}

fn parse_rex_setup(args: &[String]) -> Result<SetupCommand, String> {
    let mut key = Some(DEFAULT_REX_KEY.to_string());
    let mut print_only = false;
    let mut module_only = false;
    let mut config_path = None;
    let mut reload = true;
    let mut mux_bin = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" => return Ok(SetupCommand::Help),
            "--keybind" | "--key" => {
                let flag = args[i].as_str();
                let value = next_value(args, &mut i, flag)?;
                let trimmed = value.trim();
                if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("none") {
                    key = None;
                } else {
                    key = Some(trimmed.to_string());
                }
            }
            "--print" => print_only = true,
            "--module-only" => module_only = true,
            "--config" => config_path = Some(PathBuf::from(next_value(args, &mut i, "--config")?)),
            "--bin" => mux_bin = Some(next_value(args, &mut i, "--bin")?),
            "--no-reload" => reload = false,
            other => return Err(format!("unknown flag '{other}' for `mux setup rex`")),
        }
        i += 1;
    }

    Ok(SetupCommand::Rex(RexSetupOptions {
        key,
        print_only,
        module_only,
        config_path,
        reload,
        mux_bin: mux_bin.filter(|value| !value.trim().is_empty()),
    }))
}

fn parse_tmux_setup(args: &[String]) -> Result<SetupCommand, String> {
    let mut key = Some(DEFAULT_TMUX_KEY.to_string());
    let mut print_only = false;
    let mut module_only = false;
    let mut config_path = None;
    let mut floating_pane = false;
    let mut reload = true;
    let mut mux_bin = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" => return Ok(SetupCommand::Help),
            "--keybind" | "--key" => {
                let flag = args[i].as_str();
                let value = next_value(args, &mut i, flag)?;
                let trimmed = value.trim();
                if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("none") {
                    key = None;
                } else {
                    key = Some(trimmed.to_string());
                }
            }
            "--floating-pane" => floating_pane = true,
            "--print" => print_only = true,
            "--module-only" => module_only = true,
            "--config" => config_path = Some(PathBuf::from(next_value(args, &mut i, "--config")?)),
            "--bin" => mux_bin = Some(next_value(args, &mut i, "--bin")?),
            "--no-reload" => reload = false,
            other => return Err(format!("unknown flag '{other}' for `mux setup tmux`")),
        }
        i += 1;
    }

    Ok(SetupCommand::Tmux(TmuxSetupOptions {
        key,
        print_only,
        module_only,
        config_path,
        floating_pane,
        reload,
        mux_bin: mux_bin.filter(|value| !value.trim().is_empty()),
    }))
}

fn parse_toggle_args(args: &[String]) -> Result<SetupCommand, String> {
    let mut floating_pane = false;
    let mut tmux_bin = None;
    let mut mux_bin = None;
    let mut pane = None;
    let mut client = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" => return Ok(SetupCommand::Help),
            "--floating-pane" => floating_pane = true,
            "--tmux-bin" => tmux_bin = Some(next_value(args, &mut i, "--tmux-bin")?),
            "--bin" => mux_bin = Some(next_value(args, &mut i, "--bin")?),
            "--pane" => pane = Some(next_value(args, &mut i, "--pane")?),
            "--client" => client = Some(next_value(args, &mut i, "--client")?),
            other => return Err(format!("unknown flag '{other}' for `mux toggle`")),
        }
        i += 1;
    }

    Ok(SetupCommand::Toggle(ToggleOptions {
        floating_pane,
        tmux_bin: tmux_bin.filter(|value| !value.trim().is_empty()),
        mux_bin: mux_bin.filter(|value| !value.trim().is_empty()),
        pane: pane.filter(|value| !value.trim().is_empty()),
        client: client.filter(|value| !value.trim().is_empty()),
    }))
}

pub async fn run_command(command: SetupCommand) -> Result<()> {
    match command {
        SetupCommand::Help => {
            println!("{}", help_text());
            Ok(())
        }
        SetupCommand::Rex(opts) => run_rex_setup(opts),
        SetupCommand::Tmux(opts) => run_tmux_setup(opts),
        SetupCommand::Toggle(opts) => run_tmux_toggle(opts).await,
    }
}

pub(crate) fn helper_dir() -> Result<PathBuf> {
    let config_path = Config::get_config_path()?;
    config_path
        .parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| anyhow!("could not determine mux config directory"))
}

pub(crate) fn default_rex_config_path() -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("REX_CONFIG").filter(|value| !value.is_empty()) {
        return Ok(PathBuf::from(path));
    }
    let config_home = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|home| home.join(".config")))
        .ok_or_else(|| anyhow!("could not determine Rex config directory"))?;
    Ok(config_home.join("rex").join("init.lua"))
}

pub(crate) fn default_tmux_config_path() -> Result<PathBuf> {
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME").filter(|value| !value.is_empty()) {
        let candidate = PathBuf::from(xdg).join("tmux").join("tmux.conf");
        if candidate.exists() {
            return Ok(candidate);
        }
    }
    if let Some(home) = dirs::home_dir() {
        let xdg_default = home.join(".config").join("tmux").join("tmux.conf");
        if xdg_default.exists() {
            return Ok(xdg_default);
        }
        return Ok(home.join(".tmux.conf"));
    }
    Err(anyhow!("could not determine tmux config path"))
}

fn preferred_mux_bin(override_bin: Option<&str>) -> Option<String> {
    if let Some(bin) = override_bin.filter(|value| !value.trim().is_empty()) {
        return Some(bin.to_string());
    }
    let exe = std::env::current_exe().ok()?;
    let display = exe.to_string_lossy();
    // Avoid baking ephemeral cargo target/test paths into user config.
    if display.contains("/target/debug/") || display.contains("/target/release/") {
        return None;
    }
    Some(display.into_owned())
}

fn lua_quote(value: &str) -> String {
    let escaped = value.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

pub(crate) fn tmux_quote_arg(value: &str) -> String {
    if !value.is_empty()
        && value.chars().all(|ch| {
            ch.is_ascii_alphanumeric()
                || matches!(ch, '-' | '_' | '+' | '.' | '/' | ':' | '@' | '^')
        })
    {
        return value.to_string();
    }
    if !value.contains('\'') {
        format!("'{value}'")
    } else {
        let escaped = value
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('$', "\\$");
        format!("\"{escaped}\"")
    }
}

/// Tokenize a tmux config or shell-like command line, handling single quotes,
/// double quotes, backslash escapes, and unquoted `#` comments.
pub(crate) fn tokenize_tmux_line(line: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut has_token = false;
    let mut chars = line.chars().peekable();
    let mut in_single = false;
    let mut in_double = false;

    while let Some(ch) = chars.next() {
        if in_single {
            if ch == '\'' {
                in_single = false;
            } else {
                current.push(ch);
            }
            continue;
        }
        if in_double {
            match ch {
                '"' => in_double = false,
                '\\' => {
                    if let Some(&next) = chars.peek() {
                        if matches!(next, '"' | '\\' | '$' | '`') {
                            current.push(chars.next().unwrap());
                        } else {
                            current.push('\\');
                        }
                    } else {
                        current.push('\\');
                    }
                }
                _ => current.push(ch),
            }
            continue;
        }
        match ch {
            '#' if !has_token => break,
            c if c.is_whitespace() => {
                if has_token {
                    tokens.push(std::mem::take(&mut current));
                    has_token = false;
                }
            }
            '\'' => {
                in_single = true;
                has_token = true;
            }
            '"' => {
                in_double = true;
                has_token = true;
            }
            '\\' => {
                has_token = true;
                if let Some(next) = chars.next() {
                    current.push(next);
                }
            }
            _ => {
                has_token = true;
                current.push(ch);
            }
        }
    }
    if has_token {
        tokens.push(current);
    }
    tokens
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

fn strip_lua_line_comment(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if escaped {
            escaped = false;
            i += 1;
            continue;
        }
        if in_single {
            if b == b'\\' {
                escaped = true;
            } else if b == b'\'' {
                in_single = false;
            }
        } else if in_double {
            if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_double = false;
            }
        } else if b == b'\'' {
            in_single = true;
        } else if b == b'"' {
            in_double = true;
        } else if b == b'-' && bytes.get(i + 1) == Some(&b'-') {
            return &line[..i];
        }
        i += 1;
    }
    line
}

pub(crate) fn rex_rc_has_active_include(text: &str) -> bool {
    let active: String = text
        .lines()
        .map(strip_lua_line_comment)
        .collect::<Vec<_>>()
        .join("\n");
    active.contains("tmux-session-manager/rex.lua")
        && (active.contains("dofile") || active.contains("loadfile") || active.contains("require"))
}

pub(crate) fn rex_rc_mentions_mux(text: &str) -> bool {
    text.contains(REX_MARKER)
        || text.contains("tmux-session-manager/rex.lua")
        || text.contains("rex.exec.session")
}

fn tmux_source_target(line: &str) -> Option<String> {
    let tokens = tokenize_tmux_line(line);
    let cmd = tokens.first()?.as_str();
    if !matches!(cmd, "source-file" | "source") {
        return None;
    }
    tokens
        .iter()
        .skip(1)
        .find(|part| !part.starts_with('-'))
        .cloned()
}

pub(crate) fn tmux_rc_has_active_include_line(line: &str) -> bool {
    tmux_source_target(line)
        .is_some_and(|target| target.contains("tmux-session-manager/tmux.conf"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TmuxIncludeStatus {
    Found,
    Missing,
    UnverifiableRelative(Vec<String>),
}

fn resolve_absolute_or_home_tmux_path(target: &str) -> Option<PathBuf> {
    if target.starts_with("~/")
        || target.starts_with("$HOME/")
        || target.starts_with("${HOME}/")
        || target.starts_with('/')
    {
        Some(expand_home_vars(target))
    } else {
        None
    }
}

pub(crate) fn tmux_rc_include_status(rc_path: &Path) -> Result<TmuxIncludeStatus> {
    let text = fs::read_to_string(rc_path)?;
    if text.lines().any(tmux_rc_has_active_include_line) {
        return Ok(TmuxIncludeStatus::Found);
    }
    // Check one level of absolute/home `source-file` / `source` includes.
    // Relative `source-file` paths resolve against tmux's working directory
    // rather than the RC file's parent, so report them as unverifiable instead
    // of guessing against `rc_path.parent()`.
    let mut relative_includes = Vec::new();
    for line in text.lines() {
        let Some(target) = tmux_source_target(line) else {
            continue;
        };
        let Some(resolved) = resolve_absolute_or_home_tmux_path(&target) else {
            relative_includes.push(target);
            continue;
        };
        if let Ok(nested) = fs::read_to_string(&resolved) {
            if nested.lines().any(tmux_rc_has_active_include_line) {
                return Ok(TmuxIncludeStatus::Found);
            }
        }
    }
    if relative_includes.is_empty() {
        Ok(TmuxIncludeStatus::Missing)
    } else {
        Ok(TmuxIncludeStatus::UnverifiableRelative(relative_includes))
    }
}

pub(crate) fn tmux_rc_includes_helper(rc_path: &Path) -> Result<bool> {
    Ok(matches!(
        tmux_rc_include_status(rc_path)?,
        TmuxIncludeStatus::Found
    ))
}

pub(crate) fn tmux_rc_mentions_mux(rc_path: &Path) -> bool {
    let Ok(text) = fs::read_to_string(rc_path) else {
        return false;
    };
    if text.contains(TMUX_MARKER)
        || text.contains("tmux-session-manager/tmux.conf")
        || text.contains("@mux-toggle")
    {
        return true;
    }
    for line in text.lines() {
        let Some(target) = tmux_source_target(line) else {
            continue;
        };
        let Some(resolved) = resolve_absolute_or_home_tmux_path(&target) else {
            continue;
        };
        if let Ok(nested) = fs::read_to_string(&resolved) {
            if nested.contains(TMUX_MARKER)
                || nested.contains("tmux-session-manager/tmux.conf")
                || nested.contains("@mux-toggle")
            {
                return true;
            }
        }
    }
    false
}

pub fn render_rex_lua(mux_bin_override: Option<&str>) -> String {
    let configured_bin = preferred_mux_bin(mux_bin_override);
    let override_line = match configured_bin {
        Some(path) => format!("  local configured = {}\n", lua_quote(&path)),
        None => "  local configured = nil\n".to_string(),
    };
    format!(
        r#"-- Managed by `mux setup rex`. Re-run `mux setup rex` to update.
-- Provides the `mux_session_manager` Rex action with local cwd lookup and
-- cross-host remote snapshot + event-driven switch-back support.

local M = {{
  label = "rex-float-session-manager",
  bounds = {{ 0.20, 0.30, 0.60, 0.40 }},
}}

local last_local_session = nil

local function mux_binary()
{override_line}  if configured and configured ~= "" and not configured:find("/", 1, true) then
    return configured
  end
  local candidates = {{}}
  if configured and configured ~= "" then
    candidates[#candidates + 1] = configured
  end
  local home = os.getenv("HOME")
  if home and home ~= "" then
    candidates[#candidates + 1] = home .. "/.local/bin/mux-session-manager"
    candidates[#candidates + 1] = home .. "/.cargo/bin/mux-session-manager"
  end
  candidates[#candidates + 1] = "/opt/homebrew/bin/mux-session-manager"
  candidates[#candidates + 1] = "/usr/local/bin/mux-session-manager"
  for _, path in ipairs(candidates) do
    local file = io.open(path, "r")
    if file then
      file:close()
      return path
    end
  end
  return "mux-session-manager"
end

local function floating_layer_in_view(view, label)
  for _, window in ipairs(view.windows) do
    if window.window_id == view.active_window_id then
      for _, layer in ipairs(window.layers) do
        if layer.kind ~= "tiled" then
          for _, block in ipairs(layer.blocks) do
            if block.label == label then return layer end
          end
        end
      end
    end
  end
end

local function active_tiled_block(ctx, view)
  for _, window in ipairs(view.windows) do
    if window.window_id == view.active_window_id then
      for _, layer in ipairs(window.layers) do
        if layer.kind == "tiled" then
          for _, block in ipairs(layer.blocks) do
            if block.block_id == window.focused_block_id then
              return block
            end
          end
        end
      end
    end
  end
  return {{ block_id = ctx.block_id }}
end

local function active_directory(ctx, view)
  local block = active_tiled_block(ctx, view)
  local known = block and (block.cwd or block.pwd or block.working_directory)
  if known then return known end
  -- Never proxy block.process over a remote connection (it has no timeout).
  if ctx.server ~= nil then return nil end

  local terminal = rex.block.call("com.superlogical.terminal", "process", {{
    block_id = block.block_id,
  }})
  if not terminal then return nil end
  return (terminal.foreground and terminal.foreground.cwd)
    or (terminal.child and terminal.child.cwd)
end

local function record_local_session(session_id)
  if not session_id then return end
  local listed = rex.call("session.list")
  if type(listed) ~= "table" or type(listed.sessions) ~= "table" then return end
  for _, session in ipairs(listed.sessions) do
    if session.session_id == session_id and type(session.label) == "string" then
      last_local_session = session.label
      return
    end
  end
end

local function capture_snapshot(remote_server)
  local argv = {{ mux_binary(), "rex-handoff", "snapshot", "--remote-host", remote_server }}
  if last_local_session then
    argv[#argv + 1] = "--previous-session"
    argv[#argv + 1] = last_local_session
  end
  local result, err = rex.exec(argv, {{ timeout = 3, env = {{ REX_SERVER = false }} }})
  if not (result and result.ok and result.stdout and result.stdout ~= "") then
    rex.log("warn", "mux snapshot failed: " .. tostring(err or (result and result.stderr) or "unknown error"))
    return nil
  end
  return result.stdout:gsub("%s+$", "")
end

local function start_pick_watcher(ctx, created)
  local block_id = created and created.block_ids and created.block_ids[1]
  if not block_id or not ctx.server or not ctx.session_id then return end

  local argv = {{
    mux_binary(),
    "rex-handoff",
    "watch",
    "--server", ctx.server,
    "--session", ctx.session_id,
    "--block", block_id,
  }}
  if created.layer_id and created.layer_id ~= "" then
    argv[#argv + 1] = "--layer"
    argv[#argv + 1] = created.layer_id
  end
  if ctx.client_id and ctx.client_id ~= "" then
    argv[#argv + 1] = "--client"
    argv[#argv + 1] = ctx.client_id
  end
  local handle, err = rex.exec.start(argv, {{ detach = true, env = {{ REX_SERVER = false }} }})
  if not handle then
    rex.log("warn", "mux switch-back watcher failed to start: " .. tostring(err))
  end
end

function M.toggle(ctx)
  local view, view_err = rex.session.view{{}}
  if view_err ~= nil then error(view_err, 0) end

  local existing = floating_layer_in_view(view, M.label)
  if existing then
    local _, close_err = rex.session.close_layer{{ layer_id = existing.layer_id }}
    if close_err ~= nil then error(close_err, 0) end
    return true
  end

  local options = {{
    cwd = active_directory(ctx, view),
    command = {{ ctx.server == nil and mux_binary() or "mux-session-manager", "--no-popup" }},
  }}
  local remote_snapshot = false
  if ctx.server == nil then
    record_local_session(ctx.session_id)
  else
    local snapshot = capture_snapshot(ctx.server)
    if snapshot then
      options.env = {{
        MUX_REX_SNAPSHOT = snapshot,
        MUX_REX_HANDOFF = "osc-title",
      }}
      remote_snapshot = true
    end
  end

  local created, err = rex.session.new_layer{{
    bounds = M.bounds,
    focus = true,
    layout = rex.layout.block{{
      flavor = "com.superlogical.terminal.shell",
      label = M.label,
      options = options,
    }},
  }}
  if err ~= nil then error(err, 0) end
  if remote_snapshot then
    start_pick_watcher(ctx, created)
  end
  return true
end

function M.bind(key)
  if type(key) == "string" and key ~= "" then
    rex.bind(key, "mux_session_manager")
  end
  return M
end

rex.action{{
  name = "mux_session_manager",
  title = "Toggle Mux Session Manager",
  run = function(ctx)
    return M.toggle(ctx)
  end,
}}

return M
"#
    )
}

pub fn render_tmux_conf(floating_pane: bool, mux_bin_override: Option<&str>) -> String {
    let bin = preferred_mux_bin(mux_bin_override).unwrap_or_else(|| "mux-session-manager".into());
    let flag = if floating_pane {
        " --floating-pane"
    } else {
        ""
    };
    let toggle_cmd = format!("{} toggle{flag}", shell_quote(&bin));
    let quoted_cmd = tmux_quote_arg(&toggle_cmd);
    format!(
        "# Managed by `mux setup tmux`. Re-run `mux setup tmux` to update.\n# Bind in your tmux config with: bind-key s run-shell -b \"#{{@mux-toggle}} --pane '#{{pane_id}}' --client '#{{client_tty}}'\"\nset -gq @mux-toggle {quoted_cmd}\n"
    )
}

pub(crate) fn rex_include_block(helper_path: &Path, key: Option<&str>) -> String {
    let path_expr = lua_quote(&helper_path.display().to_string());
    match key {
        Some(binding) => format!(
            "{REX_MARKER}\ndofile({path_expr}).bind({})\n",
            lua_quote(binding)
        ),
        None => format!("{REX_MARKER}\ndofile({path_expr})\n"),
    }
}

pub(crate) fn tmux_include_block(helper_path: &Path, key: Option<&str>) -> String {
    let mut block = format!(
        "{TMUX_MARKER}\nsource-file -q {}\n",
        tmux_quote_arg(&helper_path.display().to_string())
    );
    if let Some(binding) = key {
        block.push_str(&format!(
            "bind-key {} run-shell -b \"#{{@mux-toggle}} --pane '#{{pane_id}}' --client '#{{client_tty}}'\"\n",
            tmux_quote_arg(binding)
        ));
    }
    block
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum UpsertOutcome {
    Added,
    Updated { previous_block: String },
    Unchanged,
    AlreadyCustom,
}

fn managed_rex_block_range(lines: &[&str]) -> Option<(usize, usize)> {
    let start = lines.iter().position(|line| line.trim() == REX_MARKER)?;
    let mut end = start + 1;
    if let Some(next) = lines.get(end) {
        if next.contains("tmux-session-manager/rex.lua") {
            end += 1;
        }
    }
    Some((start, end))
}

fn managed_tmux_block_range(lines: &[&str]) -> Option<(usize, usize)> {
    let start = lines.iter().position(|line| line.trim() == TMUX_MARKER)?;
    let mut end = start + 1;
    let mut seen_source = false;
    let mut seen_bind = false;
    while let Some(next) = lines.get(end) {
        if !seen_source && next.contains("tmux-session-manager/tmux.conf") {
            seen_source = true;
            end += 1;
        } else if !seen_bind
            && (next.contains("@mux-toggle")
                || (next.contains("bind-key") && next.contains("mux-session-manager")))
        {
            seen_bind = true;
            end += 1;
        } else {
            break;
        }
    }
    Some((start, end))
}

pub(crate) fn extract_managed_rex_key(text: &str) -> Option<Option<String>> {
    let lines: Vec<&str> = text.lines().collect();
    let (start, end) = managed_rex_block_range(&lines)?;
    let mut found_active = false;
    for line in &lines[start + 1..end] {
        let active = strip_lua_line_comment(line);
        if let Some(idx) = active.find(".bind(\"") {
            let after = &active[idx + 7..];
            if let Some(close) = after.find('"') {
                return Some(Some(
                    after[..close].replace("\\\"", "\"").replace("\\\\", "\\"),
                ));
            }
        }
        if active.contains("tmux-session-manager/rex.lua") {
            found_active = true;
        }
    }
    found_active.then_some(None)
}

pub(crate) fn extract_managed_tmux_key(block: &str) -> Option<Option<String>> {
    let lines: Vec<&str> = block.lines().collect();
    let (start, end) = managed_tmux_block_range(&lines)?;
    let mut found_source = false;
    for line in &lines[start..end] {
        if tmux_rc_has_active_include_line(line) {
            found_source = true;
        }
        let tokens = tokenize_tmux_line(line);
        if matches!(tokens.first().map(String::as_str), Some("bind-key" | "bind")) {
            let mut i = 1;
            while i < tokens.len() {
                let tok = tokens[i].as_str();
                if tok == "-T" || tok == "-N" {
                    i += 2;
                    continue;
                }
                if tok.starts_with('-') {
                    i += 1;
                    continue;
                }
                return Some(Some(tokens[i].clone()));
            }
        }
    }
    found_source.then_some(None)
}

fn replace_block_lines(lines: &[&str], start: usize, end: usize, block: &str) -> String {
    let block_lines: Vec<&str> = block.trim_end_matches('\n').lines().collect();
    let mut out: Vec<&str> = Vec::with_capacity(lines.len() + block_lines.len());
    out.extend_from_slice(&lines[..start]);
    out.extend_from_slice(&block_lines);
    out.extend_from_slice(&lines[end..]);
    let mut joined = out.join("\n");
    joined.push('\n');
    joined
}

fn append_block_text(existing: &str, block: &str) -> String {
    let mut updated = existing.to_string();
    if !updated.is_empty() && !updated.ends_with('\n') {
        updated.push('\n');
    }
    if !updated.is_empty() {
        updated.push('\n');
    }
    updated.push_str(block);
    updated
}

pub(crate) fn upsert_managed_rex_include(rc_path: &Path, block: &str) -> Result<UpsertOutcome> {
    let existing = if rc_path.exists() {
        fs::read_to_string(rc_path)
            .with_context(|| format!("failed to read {}", rc_path.display()))?
    } else {
        String::new()
    };
    let lines: Vec<&str> = existing.lines().collect();
    if let Some((start, end)) = managed_rex_block_range(&lines) {
        let previous_block = format!("{}\n", lines[start..end].join("\n"));
        if previous_block == block {
            return Ok(UpsertOutcome::Unchanged);
        }
        let updated = replace_block_lines(&lines, start, end, block);
        fs::write(rc_path, updated)
            .with_context(|| format!("failed to write {}", rc_path.display()))?;
        return Ok(UpsertOutcome::Updated { previous_block });
    }
    if rex_rc_has_active_include(&existing) {
        return Ok(UpsertOutcome::AlreadyCustom);
    }
    if let Some(parent) = rc_path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    let updated = append_block_text(&existing, block);
    fs::write(rc_path, updated).with_context(|| format!("failed to write {}", rc_path.display()))?;
    Ok(UpsertOutcome::Added)
}

pub(crate) fn upsert_managed_tmux_include(rc_path: &Path, block: &str) -> Result<UpsertOutcome> {
    let existing = if rc_path.exists() {
        fs::read_to_string(rc_path)
            .with_context(|| format!("failed to read {}", rc_path.display()))?
    } else {
        String::new()
    };
    let lines: Vec<&str> = existing.lines().collect();
    if let Some((start, end)) = managed_tmux_block_range(&lines) {
        let previous_block = format!("{}\n", lines[start..end].join("\n"));
        if previous_block == block {
            return Ok(UpsertOutcome::Unchanged);
        }
        let updated = replace_block_lines(&lines, start, end, block);
        fs::write(rc_path, updated)
            .with_context(|| format!("failed to write {}", rc_path.display()))?;
        return Ok(UpsertOutcome::Updated { previous_block });
    }
    if rc_path.exists() && tmux_rc_includes_helper(rc_path).unwrap_or(false) {
        return Ok(UpsertOutcome::AlreadyCustom);
    }
    if let Some(parent) = rc_path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    let updated = append_block_text(&existing, block);
    fs::write(rc_path, updated).with_context(|| format!("failed to write {}", rc_path.display()))?;
    Ok(UpsertOutcome::Added)
}

pub(crate) fn unbind_previous_tmux_key(
    tmux_bin: &str,
    previous_block: &str,
    new_key: Option<&str>,
) {
    let Some(Some(old_key)) = extract_managed_tmux_key(previous_block) else {
        return;
    };
    if new_key == Some(old_key.as_str()) {
        return;
    }
    // Only unbind if the live prefix binding still invokes mux.
    let should_unbind = Command::new(tmux_bin)
        .args(["list-keys", "-T", "prefix", &old_key])
        .output()
        .ok()
        .filter(|out| out.status.success())
        .is_some_and(|out| {
            let stdout = String::from_utf8_lossy(&out.stdout);
            stdout.contains("@mux-toggle")
                || stdout.contains("mux-session-manager")
                || stdout.contains("tmux-session-manager")
        });
    if should_unbind {
        let _ = Command::new(tmux_bin)
            .args(["unbind-key", "-T", "prefix", &old_key])
            .status();
    }
}

fn run_rex_setup(opts: RexSetupOptions) -> Result<()> {
    let rendered = render_rex_lua(opts.mux_bin.as_deref());
    if opts.print_only {
        print!("{rendered}");
        return Ok(());
    }

    let dir = helper_dir()?;
    fs::create_dir_all(&dir).with_context(|| format!("failed to create {}", dir.display()))?;
    let helper_path = dir.join("rex.lua");
    fs::write(&helper_path, &rendered)
        .with_context(|| format!("failed to write {}", helper_path.display()))?;
    println!("Wrote Rex helper: {}", helper_path.display());

    if !opts.module_only {
        let rc_path = match opts.config_path {
            Some(path) => path,
            None => default_rex_config_path()?,
        };
        let block = rex_include_block(&helper_path, opts.key.as_deref());
        match upsert_managed_rex_include(&rc_path, &block)? {
            UpsertOutcome::Added => println!("Updated Rex config: {}", rc_path.display()),
            UpsertOutcome::Updated { .. } => {
                println!("Updated managed mux block in Rex config: {}", rc_path.display())
            }
            UpsertOutcome::Unchanged | UpsertOutcome::AlreadyCustom => {
                println!("Rex config already includes mux: {}", rc_path.display())
            }
        }
    }

    if opts.reload {
        let rex = resolve_rex_binary(None);
        match Command::new(&rex)
            .env_remove("REX_SERVER")
            .args(["config", "reload"])
            .status()
        {
            Ok(status) if status.success() => println!("Reloaded Rex configuration."),
            _ => println!("Run `rex config reload` to activate the updated configuration."),
        }
    }
    Ok(())
}

fn run_tmux_setup(opts: TmuxSetupOptions) -> Result<()> {
    let rendered = render_tmux_conf(opts.floating_pane, opts.mux_bin.as_deref());
    if opts.print_only {
        print!("{rendered}");
        return Ok(());
    }

    let dir = helper_dir()?;
    fs::create_dir_all(&dir).with_context(|| format!("failed to create {}", dir.display()))?;
    let helper_path = dir.join("tmux.conf");
    fs::write(&helper_path, &rendered)
        .with_context(|| format!("failed to write {}", helper_path.display()))?;
    println!("Wrote tmux helper: {}", helper_path.display());

    let rc_path = match opts.config_path {
        Some(path) => path,
        None => default_tmux_config_path()?,
    };
    let mut previous_block = None;
    if !opts.module_only {
        let block = tmux_include_block(&helper_path, opts.key.as_deref());
        match upsert_managed_tmux_include(&rc_path, &block)? {
            UpsertOutcome::Added => println!("Updated tmux config: {}", rc_path.display()),
            UpsertOutcome::Updated { previous_block: prev } => {
                previous_block = Some(prev);
                println!("Updated managed mux block in tmux config: {}", rc_path.display());
            }
            UpsertOutcome::Unchanged | UpsertOutcome::AlreadyCustom => {
                println!("tmux config already includes mux: {}", rc_path.display())
            }
        }
    }

    if opts.reload && std::env::var_os("TMUX").is_some() {
        if let Some(prev) = previous_block.as_deref() {
            unbind_previous_tmux_key("tmux", prev, opts.key.as_deref());
        }
        let target = if opts.module_only {
            &helper_path
        } else {
            &rc_path
        };
        match Command::new("tmux").arg("source-file").arg(target).status() {
            Ok(status) if status.success() => println!("Reloaded tmux configuration."),
            _ => println!("Run `tmux source-file {}` to activate.", target.display()),
        }
    }
    Ok(())
}

fn is_mux_pane_command(start_cmd: &str, expected_exe: Option<&str>) -> bool {
    let mut trimmed = start_cmd.trim();
    if trimmed.is_empty() {
        return false;
    }
    // tmux can wrap the entire `pane_start_command` in matching outer quotes.
    if trimmed.len() >= 2
        && ((trimmed.starts_with('"') && trimmed.ends_with('"'))
            || (trimmed.starts_with('\'') && trimmed.ends_with('\'')))
    {
        trimmed = &trimmed[1..trimmed.len() - 1];
    }
    let tokens = tokenize_tmux_line(trimmed);
    let Some(first) = tokens.first() else {
        return false;
    };
    let has_no_popup = tokens.iter().any(|tok| tok == "--no-popup");
    let exe_name = Path::new(first)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(first.as_str());
    let matches_expected = expected_exe.is_some_and(|expected| {
        let expected_name = Path::new(expected)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(expected);
        first == expected || exe_name == expected_name
    });
    let mentions_mux = matches_expected
        || matches!(
            exe_name,
            "mux" | "mux-session-manager" | "tmux-session-manager"
        )
        || tokens
            .iter()
            .any(|tok| tok.contains("mux-session-manager") || tok.contains("tmux-session-manager"));
    has_no_popup && mentions_mux
}

fn centered_offset(size: &str, fallback: &str) -> String {
    let Some(raw) = size.trim().strip_suffix('%') else {
        return fallback.to_string();
    };
    let Ok(pct) = raw.parse::<u32>() else {
        return fallback.to_string();
    };
    if pct >= 100 {
        return "0%".to_string();
    }
    format!("{}%", (100 - pct) / 2)
}

async fn run_tmux_toggle(opts: ToggleOptions) -> Result<()> {
    let tmux = opts.tmux_bin.as_deref().unwrap_or("tmux");
    let exe = match opts.mux_bin.as_deref() {
        Some(path) => path.to_string(),
        None => std::env::current_exe()?
            .to_string_lossy()
            .into_owned(),
    };
    let requested_pane = opts
        .pane
        .clone()
        .or_else(|| std::env::var("TMUX_PANE").ok().filter(|v| !v.trim().is_empty()));

    let mut query_cmd = Command::new(tmux);
    query_cmd.args(["display-message", "-p"]);
    if let Some(ref pane) = requested_pane {
        query_cmd.args(["-t", pane]);
    }
    query_cmd.arg("#{pane_id}\t#{pane_start_command}\t#{session_name}\t#{pane_current_path}\t#{client_tty}");
    let output = query_cmd
        .output()
        .with_context(|| format!("failed to query tmux via {tmux}"))?;
    if !output.status.success() {
        return Err(anyhow!(
            "tmux display-message failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }

    let line = String::from_utf8_lossy(&output.stdout);
    let mut parts = line.trim_end_matches('\n').splitn(5, '\t');
    let queried_pane = parts.next().unwrap_or_default();
    let start_cmd = parts.next().unwrap_or_default();
    let session_name = parts.next().unwrap_or_default();
    let current_path = parts.next().unwrap_or_default();
    let queried_client = parts.next().unwrap_or_default();

    let pane_id = if !queried_pane.is_empty() {
        queried_pane
    } else {
        requested_pane.as_deref().unwrap_or_default()
    };
    let target_client = opts
        .client
        .as_deref()
        .filter(|c| !c.is_empty())
        .or_else(|| (!queried_client.is_empty()).then_some(queried_client));

    if !pane_id.is_empty() && is_mux_pane_command(start_cmd, Some(&exe)) {
        let status = Command::new(tmux)
            .args(["kill-pane", "-t", pane_id])
            .status()
            .with_context(|| format!("failed to close mux pane via {tmux}"))?;
        if !status.success() {
            return Err(anyhow!("tmux kill-pane failed"));
        }
        return Ok(());
    }

    let config = Config::load().await.unwrap_or_default();
    let width = if config.ui_settings.popup_width.trim().is_empty() {
        "60%".to_string()
    } else {
        config.ui_settings.popup_width.trim().to_string()
    };
    let height = if config.ui_settings.popup_height.trim().is_empty() {
        "40%".to_string()
    } else {
        config.ui_settings.popup_height.trim().to_string()
    };

    let picker_cmd = format!("{} --no-popup", shell_quote(&exe));

    if is_floating_session(session_name) {
        // Close a persistent floating session popup first, then re-invoke
        // `mux toggle` in the parent client to preserve mode and dimensions.
        let mut detach = Command::new(tmux);
        detach.arg("detach-client");
        if let Some(client) = target_client {
            detach.args(["-t", client]);
        }
        let _ = detach.status();
        let mut relaunch = format!("{} toggle", shell_quote(&exe));
        if opts.floating_pane {
            relaunch.push_str(" --floating-pane");
        }
        if let Some(custom_tmux) = opts.tmux_bin.as_deref() {
            relaunch.push_str(&format!(" --tmux-bin {}", shell_quote(custom_tmux)));
        }
        if let Some(custom_mux) = opts.mux_bin.as_deref() {
            relaunch.push_str(&format!(" --bin {}", shell_quote(custom_mux)));
        }
        let status = Command::new(tmux)
            .args(["run-shell", "-b", &relaunch])
            .status()
            .with_context(|| format!("failed to open mux via {tmux}"))?;
        if !status.success() {
            return Err(anyhow!("tmux run-shell failed"));
        }
        return Ok(());
    }

    let status = if opts.floating_pane {
        let x_offset = centered_offset(&width, "20%");
        let y_offset = centered_offset(&height, "30%");
        let mut cmd = Command::new(tmux);
        cmd.arg("new-pane");
        if !pane_id.is_empty() {
            cmd.args(["-t", pane_id]);
        }
        if !current_path.is_empty() {
            cmd.args(["-c", current_path]);
        }
        cmd.args([
            "-x",
            &width,
            "-y",
            &height,
            "-X",
            &x_offset,
            "-Y",
            &y_offset,
            "-S",
            "fg=#33ccff",
            "-R",
            "fg=#33ccff",
            &picker_cmd,
        ])
        .status()
        .with_context(|| format!("failed to open floating pane via {tmux}"))?
    } else {
        let mut cmd = Command::new(tmux);
        cmd.args(["display-popup", "-E"]);
        if let Some(client) = target_client {
            cmd.args(["-c", client]);
        }
        if !pane_id.is_empty() {
            cmd.args(["-t", pane_id]);
        }
        cmd.args(["-w", &width, "-h", &height]);
        if !current_path.is_empty() {
            cmd.args(["-d", current_path]);
        }
        cmd.arg(&picker_cmd)
            .status()
            .with_context(|| format!("failed to open tmux popup via {tmux}"))?
    };
    if !status.success() {
        return Err(anyhow!("tmux popup command exited with status {status}"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_setup_and_toggle_subcommands() {
        let rex: Vec<String> = [
            "mux",
            "setup",
            "rex",
            "--keybind",
            "cmd+k",
            "--module-only",
            "--no-reload",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        assert_eq!(
            parse_command(&rex).unwrap().unwrap(),
            SetupCommand::Rex(RexSetupOptions {
                key: Some("cmd+k".into()),
                print_only: false,
                module_only: true,
                config_path: None,
                reload: false,
                mux_bin: None,
            })
        );

        let rex_none: Vec<String> = ["mux", "setup", "rex", "--key", "none", "--print"]
            .into_iter()
            .map(String::from)
            .collect();
        assert_eq!(
            parse_command(&rex_none).unwrap().unwrap(),
            SetupCommand::Rex(RexSetupOptions {
                key: None,
                print_only: true,
                module_only: false,
                config_path: None,
                reload: true,
                mux_bin: None,
            })
        );

        let tmux: Vec<String> = ["mux", "setup", "tmux", "--floating-pane", "--keybind", "f"]
            .into_iter()
            .map(String::from)
            .collect();
        assert_eq!(
            parse_command(&tmux).unwrap().unwrap(),
            SetupCommand::Tmux(TmuxSetupOptions {
                key: Some("f".into()),
                print_only: false,
                module_only: false,
                config_path: None,
                floating_pane: true,
                reload: true,
                mux_bin: None,
            })
        );

        let toggle: Vec<String> = [
            "mux",
            "toggle",
            "--floating-pane",
            "--pane",
            "%7",
            "--client",
            "/dev/ttys001",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        assert_eq!(
            parse_command(&toggle).unwrap().unwrap(),
            SetupCommand::Toggle(ToggleOptions {
                floating_pane: true,
                tmux_bin: None,
                mux_bin: None,
                pane: Some("%7".into()),
                client: Some("/dev/ttys001".into()),
            })
        );

        let normal: Vec<String> = ["mux", "--no-popup"].into_iter().map(String::from).collect();
        assert!(parse_command(&normal).is_none());
    }

    #[test]
    fn recognizes_mux_pane_start_commands() {
        assert!(is_mux_pane_command("tmux-session-manager --no-popup", None));
        assert!(is_mux_pane_command("mux-session-manager --no-popup", None));
        assert!(is_mux_pane_command(
            "'/Users/me/.local/bin/mux-session-manager' --no-popup",
            None
        ));
        assert!(is_mux_pane_command(
            "\"'/Users/me/.local/bin/mux' --no-popup\"",
            None
        ));
        assert!(is_mux_pane_command(
            "\"'/Users/me/dir with spaces/mux-session-manager' --no-popup\"",
            None
        ));
        assert!(is_mux_pane_command(
            "'/opt/bin/custom-mux' --no-popup",
            Some("/opt/bin/custom-mux")
        ));
        assert!(is_mux_pane_command("mux --no-popup", None));
        assert!(!is_mux_pane_command("lazygit", None));
        assert!(!is_mux_pane_command("tmux-session-manager", None));
    }

    #[test]
    fn quotes_special_tmux_keys_and_tokenizes_paths() {
        assert_eq!(tmux_quote_arg("s"), "s");
        assert_eq!(tmux_quote_arg("C-s"), "C-s");
        assert_eq!(tmux_quote_arg(";"), "';'");
        assert_eq!(tmux_quote_arg("'"), "\"'\"");
        assert_eq!(
            tokenize_tmux_line("source-file -q \"$HOME/config files/keymaps.conf\" # comment"),
            vec!["source-file", "-q", "$HOME/config files/keymaps.conf"]
        );
    }

    #[test]
    fn detects_active_rex_includes_and_ignores_comments() {
        assert!(rex_rc_has_active_include(
            "dofile(\"/Users/me/.config/tmux-session-manager/rex.lua\").bind(\"ctrl+a>s\")\n"
        ));
        assert!(rex_rc_has_active_include(
            "local p = (os.getenv(\"HOME\") or \"\") .. \"/.config/tmux-session-manager/rex.lua\"\nlocal ok, m = pcall(dofile, p)\n"
        ));
        assert!(!rex_rc_has_active_include(
            "-- mux-session-manager\n-- dofile(\"/Users/me/.config/tmux-session-manager/rex.lua\")\n"
        ));
        assert!(!rex_rc_has_active_include("-- mux-session-manager\n"));
    }

    #[test]
    fn computes_centered_offsets() {
        assert_eq!(centered_offset("60%", "20%"), "20%");
        assert_eq!(centered_offset("40%", "30%"), "30%");
        assert_eq!(centered_offset("80%", "10%"), "10%");
        assert_eq!(centered_offset("100%", "0%"), "0%");
        assert_eq!(centered_offset("invalid", "20%"), "20%");
    }
}
