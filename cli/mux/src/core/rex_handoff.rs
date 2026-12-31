use std::io::Write;
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration as StdDuration;

use anyhow::{anyhow, Context, Result};
use chrono::{Duration, Utc};
use serde_json::Value;
use tokio::io::AsyncReadExt;
use tokio::process::Command;

use crate::core::session::TmuxSession;

pub const SNAPSHOT_ENV: &str = "MUX_REX_SNAPSHOT";
pub const HANDOFF_ENV: &str = "MUX_REX_HANDOFF";
pub const HANDOFF_OSC_TITLE: &str = "osc-title";
pub const OSC_TITLE_PREFIX: &str = "mux-rex-select:";
pub const SNAPSHOT_LIMIT: usize = 64 * 1024;

const REX_APP_BUNDLE_BIN: &str =
    "/Applications/Rex.app/Contents/Helpers/Rex Server.rex/Contents/MacOS/rex";
const REX_APP_SUPPORT_SUFFIX: &str =
    "Library/Application Support/com.superlogical.rex/RexServer/Versions/Current/Rex Server.app/Contents/MacOS/rex";
const SNAPSHOT_TIMEOUT_MS: u64 = 2_000;
const DEFAULT_WATCH_DURATION: &str = "10m";

/// Embedded Rex 1.0.1 Lua watcher run via `rex -S <server> do -s <session> --for <dur> -e ...`.
/// Connects over Rex's existing transport (SSH, custom ports, Tailscale) with zero polling:
/// listens for the picker's OSC 2 title handoff (`mux-rex-select:<session_id>`) or block close,
/// closes the remote floating layer, switches the local Mac client, and exits immediately.
pub const WATCHER_LUA: &str = r#"
local block_id = rex.args.block_id
local layer_id = rex.args.layer_id
local client_id = rex.args.client_id
local rex_bin = rex.args.rex_bin or "rex"

if type(block_id) ~= "string" or block_id == "" then
  rex.stop(0)
  return
end

local handled = false
local selecting = false

local function extract_session_id(title)
  if type(title) ~= "string" then return nil end
  return title:match("^mux%-rex%-select:(session:[%w%-]+)$")
end

local function select_local(session_id)
  if handled or selecting then return end
  selecting = true
  local current = rex.block.call("com.superlogical.terminal", "title", { block_id = block_id })
  if not current or extract_session_id(current.title) ~= session_id then
    selecting = false
    return
  end
  local argv = { rex_bin }
  if type(client_id) == "string" and client_id ~= "" then
    argv[#argv + 1] = "-C"
    argv[#argv + 1] = client_id
  end
  argv[#argv + 1] = "do"
  argv[#argv + 1] = "session.select"
  argv[#argv + 1] = "session_id=" .. session_id
  local res, err = rex.exec(argv, { timeout = 5, env = { REX_SERVER = false } })
  if not (res and res.ok) then
    selecting = false
    rex.log("warn", "mux local select failed: " .. tostring(err or (res and res.stderr) or "unknown error"))
    return
  end
  handled = true
  if type(layer_id) == "string" and layer_id ~= "" then
    pcall(function() rex.session.close_layer{ layer_id = layer_id } end)
  end
  rex.stop(0)
end

rex.on("terminal.title_changed", function(ctx, ev)
  if handled or ctx.block_id ~= block_id then return end
  local sid = extract_session_id(ev and ev.title)
  if sid then select_local(sid) end
end)

rex.on("block_closed", function(ctx, ev)
  if handled then return end
  local closed_id = (ev and ev.block_id) or ctx.block_id
  if closed_id == block_id then
    handled = true
    rex.stop(0)
  end
end)

-- Close the startup race if the user already picked or closed before we connected.
local current = rex.block.call("com.superlogical.terminal", "title", { block_id = block_id })
if not current then
  handled = true
  rex.stop(0)
  return
end
local sid = extract_session_id(current.title)
if sid then select_local(sid) end
"#;

#[derive(Clone, Debug)]
pub struct LocalSnapshot {
    pub host_id: String,
    pub previous_session: Option<String>,
    pub remote_host: Option<String>,
    pub sessions: Vec<SnapshotSession>,
}

#[derive(Clone, Debug)]
pub struct SnapshotSession {
    pub id: String,
    pub label: String,
}

#[derive(Debug)]
pub struct RexHandoff {
    snapshot: Option<LocalSnapshot>,
    error: Option<String>,
    remote_known: AtomicBool,
    remote_value: AtomicBool,
}

impl RexHandoff {
    pub fn from_env() -> Self {
        let raw = std::env::var(SNAPSHOT_ENV)
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());
        let (snapshot, error) = match raw {
            None => (None, None),
            Some(raw) => match parse_snapshot(&raw) {
                Ok(snapshot) => (Some(snapshot), None),
                Err(error) => (None, Some(error.to_string())),
            },
        };
        Self {
            snapshot,
            error,
            remote_known: AtomicBool::new(false),
            remote_value: AtomicBool::new(false),
        }
    }

    pub fn is_remote_for(&self, live_host_id: Option<&str>) -> bool {
        self.snapshot
            .as_ref()
            .zip(live_host_id)
            .is_some_and(|(snapshot, host)| host != snapshot.host_id)
    }

    pub fn record_live_host(&self, live_host_id: Option<&str>) -> bool {
        let is_remote = self.is_remote_for(live_host_id);
        self.remote_value.store(is_remote, Ordering::Relaxed);
        self.remote_known.store(true, Ordering::Relaxed);
        is_remote
    }

    pub fn sessions(&self) -> Vec<TmuxSession> {
        let Some(snapshot) = self.snapshot.as_ref() else {
            return Vec::new();
        };
        snapshot
            .sessions
            .iter()
            .enumerate()
            .map(|(index, session)| TmuxSession {
                id: session.id.clone(),
                name: session.label.clone(),
                last_attached: Utc::now() - Duration::seconds(index as i64),
                windows: 0,
                attached: false,
                current_path: None,
            })
            .collect()
    }

    pub fn match_session_id(&self, session: &str) -> Result<Option<String>> {
        if session.contains(" (remote:") {
            return Ok(None);
        }
        let Some(snapshot) = self.snapshot.as_ref() else {
            return Ok(None);
        };
        let matches: Vec<&str> = snapshot
            .sessions
            .iter()
            .filter(|item| item.label == session || item.id == session)
            .map(|item| item.id.as_str())
            .collect();
        match matches.as_slice() {
            [] => Ok(None),
            [id] => Ok(Some((*id).to_string())),
            _ => Err(anyhow!(
                "Rex snapshot has multiple sessions named '{session}'"
            )),
        }
    }

    pub fn has_session(&self, session: &str) -> bool {
        if session.contains(" (remote:") {
            return false;
        }
        self.snapshot.as_ref().is_some_and(|snapshot| {
            snapshot
                .sessions
                .iter()
                .any(|item| item.label == session || item.id == session)
        })
    }

    pub fn is_remote_local_row(&self, session: &str, live_host_id: Option<&str>) -> bool {
        self.is_remote_for(live_host_id) && self.has_session(session)
    }

    pub fn previous_session(
        &self,
        sessions: &[TmuxSession],
        live_host_id: Option<&str>,
    ) -> Option<String> {
        if !self.is_remote_for(live_host_id) {
            return None;
        }
        let previous = self.snapshot.as_ref()?.previous_session.as_deref()?;
        sessions
            .iter()
            .find(|session| session.name == previous || session.id == previous)
            .map(|session| session.name.clone())
    }

    pub fn remote_host_label(&self, whoami: &Value) -> String {
        if let Some(name) = whoami["host"]
            .as_str()
            .or_else(|| whoami["hostname"].as_str())
            .or_else(|| whoami["server_name"].as_str())
            .or_else(|| whoami["tailscale"]["dns_name"].as_str())
            .filter(|name| !name.is_empty())
        {
            return name.to_string();
        }
        if let Some(remote_host) = self
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.remote_host.as_deref())
        {
            return remote_host.to_string();
        }
        "remote".to_string()
    }

    pub fn osc_title_enabled() -> bool {
        std::env::var(HANDOFF_ENV)
            .ok()
            .is_some_and(|value| value.trim().eq_ignore_ascii_case(HANDOFF_OSC_TITLE))
    }

    pub fn is_snapshot_row_cached(&self, session: &str) -> bool {
        if self.snapshot.is_none() {
            return false;
        }
        let remote = if self.remote_known.load(Ordering::Relaxed) {
            self.remote_value.load(Ordering::Relaxed)
        } else {
            Self::osc_title_enabled()
        };
        remote && self.has_session(session)
    }

    pub fn needs_feedback(&self, session: &str) -> bool {
        self.is_snapshot_row_cached(session)
    }

    pub fn waits_for_close(&self, session: &str) -> bool {
        self.is_snapshot_row_cached(session) && Self::osc_title_enabled()
    }

    pub fn clear_selection(&self) {
        if !Self::osc_title_enabled() {
            return;
        }
        let mut stdout = std::io::stdout().lock();
        let _ = stdout.write_all(b"\x1b]2;\x07");
        let _ = stdout.flush();
    }

    pub fn emit_selection(&self, session: &str, live_host_id: Option<&str>) -> Result<bool> {
        if !self.is_remote_for(live_host_id) {
            return Ok(false);
        }
        let Some(id) = self.match_session_id(session)? else {
            return Ok(false);
        };
        if !Self::osc_title_enabled() {
            return Err(anyhow!(
                "local Rex session '{session}' requires {HANDOFF_ENV}={HANDOFF_OSC_TITLE} so the Mac client can switch"
            ));
        }
        let sequence = format!("\x1b]2;{OSC_TITLE_PREFIX}{id}\x07");
        let mut stdout = std::io::stdout().lock();
        stdout.write_all(sequence.as_bytes())?;
        stdout.flush()?;
        Ok(true)
    }

    pub fn diagnostics(
        &self,
        whoami: &Value,
        sessions: &[TmuxSession],
        previous: Option<&str>,
    ) -> String {
        let live_host = whoami["host_id"].as_str().unwrap_or("unknown");
        let endpoint = whoami["endpoint"]
            .as_str()
            .or_else(|| whoami["server"].as_str())
            .unwrap_or("unknown");
        let snapshot_host = self
            .snapshot
            .as_ref()
            .map(|snapshot| snapshot.host_id.as_str())
            .unwrap_or("none");
        let remote = self.is_remote_for(whoami["host_id"].as_str());
        let mut lines = vec![
            "Rex context:".to_string(),
            format!(
                "  REX_SERVER: {}",
                std::env::var("REX_SERVER")
                    .ok()
                    .filter(|value| !value.trim().is_empty())
                    .unwrap_or_else(|| "unset".to_string())
            ),
            format!("  live host_id: {live_host}"),
            format!("  live endpoint: {endpoint}"),
            format!("  snapshot host_id: {snapshot_host}"),
            format!(
                "  snapshot error: {}",
                self.error.as_deref().unwrap_or("none")
            ),
            format!("  remote context: {remote}"),
            format!("  handoff mode: {}", if Self::osc_title_enabled() { HANDOFF_OSC_TITLE } else { "none" }),
            format!(
                "  snapshot sessions: {}",
                self.snapshot
                    .as_ref()
                    .map(|snapshot| snapshot.sessions.len())
                    .unwrap_or(0)
            ),
            format!("  previous session: {}", previous.unwrap_or("none")),
        ];
        for session in sessions {
            let source = if session.name.contains(" (remote:") {
                "remote"
            } else if self.has_session(&session.name) {
                "snapshot"
            } else {
                "live"
            };
            lines.push(format!("  row: {} [{source}]", session.name));
        }
        lines.join("\n")
    }
}

pub fn parse_snapshot(raw: &str) -> Result<LocalSnapshot> {
    if raw.len() > SNAPSHOT_LIMIT {
        return Err(anyhow!(
            "Rex snapshot is larger than {SNAPSHOT_LIMIT} bytes"
        ));
    }
    let value: Value =
        serde_json::from_str(raw).map_err(|error| anyhow!("invalid Rex snapshot: {error}"))?;
    let host_id = value["host_id"]
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| anyhow!("Rex snapshot is missing host_id"))?
        .to_string();
    let previous_session = value["previous_session"]
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let remote_host = value["remote_host"]
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let sessions = value["sessions"]
        .as_array()
        .ok_or_else(|| anyhow!("Rex snapshot is missing sessions"))?
        .iter()
        .filter_map(|session| {
            let id = session["session_id"].as_str()?.trim();
            let label = session["label"].as_str().unwrap_or(id).trim();
            if id.is_empty() || label.is_empty() {
                return None;
            }
            Some(SnapshotSession {
                id: id.to_string(),
                label: label.to_string(),
            })
        })
        .collect();
    Ok(LocalSnapshot {
        host_id,
        previous_session,
        remote_host,
        sessions,
    })
}

#[derive(Debug, PartialEq, Eq)]
pub enum HandoffCommand {
    Snapshot {
        remote_host: Option<String>,
        previous_session: Option<String>,
        rex_bin: Option<String>,
    },
    Watch {
        server: String,
        session: String,
        block: String,
        layer: Option<String>,
        client: Option<String>,
        duration: String,
        rex_bin: Option<String>,
    },
}

/// Parse `mux rex-handoff <snapshot|watch> ...` ahead of the main picker CLI.
pub fn parse_command(argv: &[String]) -> Option<Result<HandoffCommand, String>> {
    if argv.get(1).map(String::as_str) != Some("rex-handoff") {
        return None;
    }
    let Some(sub) = argv.get(2).map(String::as_str) else {
        return Some(Err(
            "usage: rex-handoff <snapshot|watch> [options]".to_string()
        ));
    };
    let rest = &argv[3..];
    Some(match sub {
        "snapshot" => parse_snapshot_args(rest),
        "watch" => parse_watch_args(rest),
        other => Err(format!(
            "unknown rex-handoff subcommand '{other}'; expected 'snapshot' or 'watch'"
        )),
    })
}

fn next_flag_value(args: &[String], index: &mut usize, flag: &str) -> Result<String, String> {
    *index += 1;
    args.get(*index)
        .cloned()
        .ok_or_else(|| format!("missing value for {flag}"))
}

fn parse_snapshot_args(args: &[String]) -> Result<HandoffCommand, String> {
    let mut remote_host = None;
    let mut previous_session = None;
    let mut rex_bin = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--remote-host" => remote_host = Some(next_flag_value(args, &mut i, "--remote-host")?),
            "--previous-session" => {
                previous_session = Some(next_flag_value(args, &mut i, "--previous-session")?)
            }
            "--rex-bin" => rex_bin = Some(next_flag_value(args, &mut i, "--rex-bin")?),
            other => return Err(format!("unknown rex-handoff snapshot flag '{other}'")),
        }
        i += 1;
    }
    Ok(HandoffCommand::Snapshot {
        remote_host: remote_host.filter(|value| !value.trim().is_empty()),
        previous_session: previous_session.filter(|value| !value.trim().is_empty()),
        rex_bin: rex_bin.filter(|value| !value.trim().is_empty()),
    })
}

fn parse_watch_args(args: &[String]) -> Result<HandoffCommand, String> {
    let mut server = None;
    let mut session = None;
    let mut block = None;
    let mut layer = None;
    let mut client = None;
    let mut duration = DEFAULT_WATCH_DURATION.to_string();
    let mut rex_bin = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--server" => server = Some(next_flag_value(args, &mut i, "--server")?),
            "--session" => session = Some(next_flag_value(args, &mut i, "--session")?),
            "--block" => block = Some(next_flag_value(args, &mut i, "--block")?),
            "--layer" => layer = Some(next_flag_value(args, &mut i, "--layer")?),
            "--client" => client = Some(next_flag_value(args, &mut i, "--client")?),
            "--for" => duration = next_flag_value(args, &mut i, "--for")?,
            "--rex-bin" => rex_bin = Some(next_flag_value(args, &mut i, "--rex-bin")?),
            other => return Err(format!("unknown rex-handoff watch flag '{other}'")),
        }
        i += 1;
    }
    Ok(HandoffCommand::Watch {
        server: server
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| "rex-handoff watch requires --server".to_string())?,
        session: session
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| "rex-handoff watch requires --session".to_string())?,
        block: block
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| "rex-handoff watch requires --block".to_string())?,
        layer: layer.filter(|value| !value.trim().is_empty()),
        client: client.filter(|value| !value.trim().is_empty()),
        duration,
        rex_bin: rex_bin.filter(|value| !value.trim().is_empty()),
    })
}

pub fn resolve_rex_binary(override_bin: Option<&str>) -> String {
    if let Some(bin) = override_bin.filter(|value| !value.trim().is_empty()) {
        return bin.to_string();
    }
    if Path::new(REX_APP_BUNDLE_BIN).exists() {
        return REX_APP_BUNDLE_BIN.to_string();
    }
    if let Some(home) = dirs::home_dir() {
        let candidate = home.join(REX_APP_SUPPORT_SUFFIX);
        if candidate.exists() {
            return candidate.to_string_lossy().into_owned();
        }
    }
    "rex".to_string()
}

pub async fn run_command(command: HandoffCommand) -> Result<()> {
    match command {
        HandoffCommand::Snapshot {
            remote_host,
            previous_session,
            rex_bin,
        } => {
            let binary = resolve_rex_binary(rex_bin.as_deref());
            let json = capture_local_snapshot(&binary, remote_host, previous_session).await?;
            println!("{json}");
            Ok(())
        }
        HandoffCommand::Watch {
            server,
            session,
            block,
            layer,
            client,
            duration,
            rex_bin,
        } => {
            let binary = resolve_rex_binary(rex_bin.as_deref());
            watch_remote_picker(&binary, &server, &session, &block, layer, client, &duration).await
        }
    }
}

async fn run_local_rex_json(binary: &str, args: &[&str]) -> Result<Value> {
    let mut cmd = Command::new(binary);
    cmd.env_remove("REX_SERVER")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = cmd
        .spawn()
        .with_context(|| format!("failed to start {binary}"))?;
    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| anyhow!("rex stdout was not piped"))?;
    let mut stderr = child
        .stderr
        .take()
        .ok_or_else(|| anyhow!("rex stderr was not piped"))?;
    let collect = async {
        let mut stdout_buf = Vec::new();
        let mut stderr_buf = Vec::new();
        let (_, _, status) = tokio::try_join!(
            stdout.read_to_end(&mut stdout_buf),
            stderr.read_to_end(&mut stderr_buf),
            child.wait(),
        )?;
        Ok::<_, std::io::Error>((status, stdout_buf, stderr_buf))
    };
    let (status, stdout_buf, stderr_buf) =
        match tokio::time::timeout(StdDuration::from_millis(SNAPSHOT_TIMEOUT_MS), collect).await {
            Ok(result) => result?,
            Err(_) => {
                let _ = child.kill().await;
                return Err(anyhow!(
                    "local rex command timed out after {SNAPSHOT_TIMEOUT_MS}ms"
                ));
            }
        };
    if !status.success() {
        return Err(anyhow!(
            "local rex command failed: {}",
            String::from_utf8_lossy(&stderr_buf).trim()
        ));
    }
    serde_json::from_slice(&stdout_buf).context("local rex returned invalid JSON")
}

pub async fn capture_local_snapshot(
    binary: &str,
    remote_host: Option<String>,
    previous_session: Option<String>,
) -> Result<String> {
    let (whoami, listing) = tokio::try_join!(
        run_local_rex_json(binary, &["whoami", "--json"]),
        run_local_rex_json(binary, &["ls", "--json"]),
    )?;
    let host_id = whoami["host_id"]
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| anyhow!("local rex whoami JSON missing host_id"))?;
    let sessions = listing["sessions"]
        .as_array()
        .ok_or_else(|| anyhow!("local rex ls JSON missing sessions"))?;
    let mut payload = serde_json::json!({
        "host_id": host_id,
        "sessions": sessions,
    });
    if let Some(previous) = previous_session {
        payload["previous_session"] = Value::String(previous);
    }
    if let Some(remote) = remote_host {
        payload["remote_host"] = Value::String(remote);
    }
    let encoded = serde_json::to_string(&payload)?;
    if encoded.len() > SNAPSHOT_LIMIT {
        return Err(anyhow!(
            "captured Rex snapshot exceeds {SNAPSHOT_LIMIT} bytes"
        ));
    }
    Ok(encoded)
}

async fn watch_remote_picker(
    binary: &str,
    server: &str,
    session: &str,
    block: &str,
    layer: Option<String>,
    client: Option<String>,
    duration: &str,
) -> Result<()> {
    let watcher_args = serde_json::json!({
        "block_id": block,
        "layer_id": layer.unwrap_or_default(),
        "client_id": client.unwrap_or_default(),
        "rex_bin": binary,
    })
    .to_string();

    let status = Command::new(binary)
        .env_remove("REX_SERVER")
        .args([
            "-S",
            server,
            "do",
            "-s",
            session,
            "--for",
            duration,
            "-e",
            WATCHER_LUA,
            "--args",
            &watcher_args,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await
        .with_context(|| format!("failed to launch watcher via {binary}"))?;

    if !status.success() {
        return Err(anyhow!("rex watcher exited with status {status}"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_snapshot_and_watch_subcommands() {
        let snap: Vec<String> = [
            "mux-session-manager",
            "rex-handoff",
            "snapshot",
            "--remote-host",
            "jdurand@192.168.1.177",
            "--previous-session",
            "dotfiles",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        assert_eq!(
            parse_command(&snap).unwrap().unwrap(),
            HandoffCommand::Snapshot {
                remote_host: Some("jdurand@192.168.1.177".into()),
                previous_session: Some("dotfiles".into()),
                rex_bin: None,
            }
        );

        let watch: Vec<String> = [
            "mux",
            "rex-handoff",
            "watch",
            "--server",
            "studio",
            "--session",
            "session:r1",
            "--block",
            "block:b1",
            "--layer",
            "layer:l1",
            "--client",
            "client:c1",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        assert_eq!(
            parse_command(&watch).unwrap().unwrap(),
            HandoffCommand::Watch {
                server: "studio".into(),
                session: "session:r1".into(),
                block: "block:b1".into(),
                layer: Some("layer:l1".into()),
                client: Some("client:c1".into()),
                duration: "10m".into(),
                rex_bin: None,
            }
        );

        let normal: Vec<String> = ["mux", "--no-popup"].into_iter().map(String::from).collect();
        assert!(parse_command(&normal).is_none());
    }
}
