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

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" => return Ok(SetupCommand::Help),
            "--floating-pane" => floating_pane = true,
            "--tmux-bin" => tmux_bin = Some(next_value(args, &mut i, "--tmux-bin")?),
            "--bin" => mux_bin = Some(next_value(args, &mut i, "--bin")?),
            other => return Err(format!("unknown flag '{other}' for `mux toggle`")),
        }
        i += 1;
    }

    Ok(SetupCommand::Toggle(ToggleOptions {
        floating_pane,
        tmux_bin: tmux_bin.filter(|value| !value.trim().is_empty()),
        mux_bin: mux_bin.filter(|value| !value.trim().is_empty()),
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
{override_line}  local candidates = {{}}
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
    command = {{ "mux-session-manager", "--no-popup" }},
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
    format!(
        "# Managed by `mux setup tmux`. Re-run `mux setup tmux` to update.\n# Bind in your tmux config with: bind-key s run-shell -b \"#{{@mux-toggle}}\"\nset -gq @mux-toggle \"{toggle_cmd}\"\n"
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
        "{TMUX_MARKER}\nsource-file -q \"{}\"\n",
        helper_path.display()
    );
    if let Some(binding) = key {
        block.push_str(&format!(
            "bind-key {binding} run-shell -b \"#{{@mux-toggle}}\"\n"
        ));
    }
    block
}

pub(crate) fn append_include_if_missing(
    rc_path: &Path,
    marker: &str,
    helper_needle: &str,
    block: &str,
) -> Result<bool> {
    let existing = if rc_path.exists() {
        fs::read_to_string(rc_path)
            .with_context(|| format!("failed to read {}", rc_path.display()))?
    } else {
        String::new()
    };
    if existing.contains(marker) || existing.contains(helper_needle) {
        return Ok(false);
    }
    if let Some(parent) = rc_path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    let mut updated = existing;
    if !updated.is_empty() && !updated.ends_with('\n') {
        updated.push('\n');
    }
    if !updated.is_empty() {
        updated.push('\n');
    }
    updated.push_str(block);
    fs::write(rc_path, updated).with_context(|| format!("failed to write {}", rc_path.display()))?;
    Ok(true)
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
        let added = append_include_if_missing(
            &rc_path,
            REX_MARKER,
            "tmux-session-manager/rex.lua",
            &block,
        )?;
        if added {
            println!("Updated Rex config: {}", rc_path.display());
        } else {
            println!("Rex config already includes mux: {}", rc_path.display());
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
    if !opts.module_only {
        let block = tmux_include_block(&helper_path, opts.key.as_deref());
        let added = append_include_if_missing(
            &rc_path,
            TMUX_MARKER,
            "tmux-session-manager/tmux.conf",
            &block,
        )?;
        if added {
            println!("Updated tmux config: {}", rc_path.display());
        } else {
            println!("tmux config already includes mux: {}", rc_path.display());
        }
    }

    if opts.reload && std::env::var_os("TMUX").is_some() {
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

fn is_mux_pane_command(start_cmd: &str) -> bool {
    let trimmed = start_cmd.trim();
    if trimmed.is_empty() {
        return false;
    }
    let has_no_popup = trimmed.split_whitespace().any(|tok| tok == "--no-popup");
    let mentions_mux = trimmed.contains("mux-session-manager")
        || trimmed.contains("tmux-session-manager")
        || trimmed
            .split_whitespace()
            .next()
            .is_some_and(|first| first == "mux" || first.ends_with("/mux"));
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
    let output = Command::new(tmux)
        .args([
            "display-message",
            "-p",
            "#{pane_id}\t#{pane_start_command}\t#{session_name}\t#{pane_current_path}",
        ])
        .output()
        .with_context(|| format!("failed to query tmux via {tmux}"))?;
    if !output.status.success() {
        return Err(anyhow!(
            "tmux display-message failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }

    let line = String::from_utf8_lossy(&output.stdout);
    let mut parts = line.trim_end_matches('\n').splitn(4, '\t');
    let pane_id = parts.next().unwrap_or_default();
    let start_cmd = parts.next().unwrap_or_default();
    let session_name = parts.next().unwrap_or_default();
    let current_path = parts.next().unwrap_or_default();

    if !pane_id.is_empty() && is_mux_pane_command(start_cmd) {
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

    let exe = match opts.mux_bin {
        Some(path) => path,
        None => std::env::current_exe()?
            .to_string_lossy()
            .into_owned(),
    };
    let picker_cmd = format!("{} --no-popup", shell_quote(&exe));

    if is_floating_session(session_name) {
        // Close a persistent floating session popup first, then open mux.
        let _ = Command::new(tmux).arg("detach-client").status();
        let status = Command::new(tmux)
            .args(["run-shell", "-b", &shell_quote(&exe)])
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
        cmd.args(["display-popup", "-E", "-w", &width, "-h", &height]);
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

        let toggle: Vec<String> = ["mux", "toggle", "--floating-pane"]
            .into_iter()
            .map(String::from)
            .collect();
        assert_eq!(
            parse_command(&toggle).unwrap().unwrap(),
            SetupCommand::Toggle(ToggleOptions {
                floating_pane: true,
                tmux_bin: None,
                mux_bin: None,
            })
        );

        let normal: Vec<String> = ["mux", "--no-popup"].into_iter().map(String::from).collect();
        assert!(parse_command(&normal).is_none());
    }

    #[test]
    fn recognizes_mux_pane_start_commands() {
        assert!(is_mux_pane_command("tmux-session-manager --no-popup"));
        assert!(is_mux_pane_command("mux-session-manager --no-popup"));
        assert!(is_mux_pane_command("'/Users/me/.local/bin/mux-session-manager' --no-popup"));
        assert!(is_mux_pane_command("mux --no-popup"));
        assert!(!is_mux_pane_command("lazygit"));
        assert!(!is_mux_pane_command("tmux-session-manager"));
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
