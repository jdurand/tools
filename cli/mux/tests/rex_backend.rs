use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::Mutex;
use tmux_session_manager::core::backend::SessionBackend;
use tmux_session_manager::core::rex::RexClient;
use tmux_session_manager::plugins::recent::RecentPlugin;
use tmux_session_manager::plugins::SessionPlugin;

static ENV_LOCK: Mutex<()> = Mutex::new(());

const MAC_SERVER: &str = "unix:///Users/example/Library/Application%20Support/rex/server.sock";
const SNAPSHOT: &str = r#"{"host_id":"mac-host","previous_session":"dotfiles","sessions":[{"session_id":"session:local-a","label":"dotfiles"},{"session_id":"session:local-b","label":"quick-terminal"},{"session_id":"session:local-c","label":"notes"}]}"#;

struct FakeRex {
    dir: tempfile::TempDir,
    binary: PathBuf,
}

impl FakeRex {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let binary = dir.path().join("rex");
        fs::write(&binary, FAKE_REX).unwrap();
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(dir.path().join("state.json"), default_state()).unwrap();
        Self { dir, binary }
    }

    fn state_path(&self) -> PathBuf {
        self.dir.path().join("state.json")
    }

    fn log_path(&self) -> PathBuf {
        self.dir.path().join("rex.log")
    }
}

fn default_state() -> &'static str {
    r#"{
      "local": {
        "host_id": "mac-host",
        "endpoint": "unix:///Users/example/Library/Application%20Support/rex/server.sock",
        "dns_name": "mac.example.ts.net",
        "session_id": "session:local-a",
        "sessions": [
          {"session_id": "session:local-a", "label": "dotfiles"},
          {"session_id": "session:local-b", "label": "quick-terminal"},
          {"session_id": "session:local-c", "label": "notes"}
        ],
        "clients": [
          {"client_id": "client:mac-app", "info": {"kind": "app"}, "principal": {"transport": "unix"}}
        ],
        "hosts": [
          {"host": {"endpoints": ["ssh://user@192.0.2.10"], "id": "host:remote", "label": "user@192.0.2.10"}, "from": "home", "held": false}
        ]
      },
      "remote": {
        "host_id": "remote-host",
        "endpoint": "unix:///run/user/1000/rex/server.sock",
        "dns_name": "remote.example.ts.net",
        "session_id": "session:remote-a",
        "sessions": [
          {"session_id": "session:remote-a", "label": "remote-console"},
          {"session_id": "session:remote-b", "label": "remote-build"}
        ],
        "clients": [
          {"client_id": "client:remote-app", "info": {"kind": "app"}, "principal": {"transport": "unix"}}
        ],
        "hosts": []
      }
    }"#
}

const FAKE_REX: &str = r#"#!/usr/bin/env python3
import json, os, sys
from urllib.parse import unquote

state_path = os.environ["FAKE_REX_STATE"]
log_path = os.environ.get("FAKE_REX_LOG")
args = sys.argv[1:]
if log_path:
    with open(log_path, "a", encoding="utf-8") as log:
        server_flag = None
        for i, arg in enumerate(args):
            if arg in ("--server", "-S") and i + 1 < len(args):
                server_flag = args[i + 1]
                break
        log.write(json.dumps({"server_flag": server_flag, "env": os.environ.get("REX_SERVER"), "machine": os.environ.get("FAKE_REX_MACHINE"), "args": args}) + "\n")

server = None
client = None
filtered = []
i = 0
while i < len(args):
    arg = args[i]
    if arg in ("--server", "-S") and i + 1 < len(args):
        server = args[i + 1]
        i += 2
        continue
    if arg == "--timeout" and i + 1 < len(args):
        i += 2
        continue
    if arg in ("--client", "-C") and i + 1 < len(args):
        client = args[i + 1]
        i += 2
        continue
    filtered.append(arg)
    i += 1

def canon(value):
    if not value:
        return value
    value = unquote(value)
    if value in (
        "unix:///Users/example/Library/Application Support/rex/server.sock",
        "unix:/Users/example/Library/Application Support/rex/server.sock",
    ):
        return "local"
    if value in ("unix:///run/user/1000/rex/server.sock", "unix:/run/user/1000/rex/server.sock"):
        return "remote"
    if value.startswith("ssh://"):
        return "remote"
    return value

if server is None:
    server = os.environ.get("REX_SERVER") or os.environ.get("FAKE_REX_MACHINE") or "local"
server = canon(server)

with open(state_path, encoding="utf-8") as fh:
    state = json.load(fh)

host = state.get(server)
if host is None:
    sys.stderr.write(f"unknown server {server}\n")
    sys.exit(4)

def dump(value):
    json.dump(value, sys.stdout)
    sys.stdout.write("\n")

cmd = filtered[0] if filtered else ""
if cmd == "whoami":
    dump({
        "host_id": host["host_id"],
        "endpoint": host["endpoint"],
        "session_id": host["session_id"],
        "principal": {"transport": "unix"},
        "tailscale": {
            "state": "running",
            "dns_name": host["dns_name"],
            "allow_tailnet_members": False,
            "https": {"url": "https://" + host["dns_name"]},
        },
    })
elif cmd == "ls":
    dump({"sessions": host["sessions"]})
elif cmd == "home":
    dump({
        "home": {
            "this_machine": True,
            "label": "",
            "endpoint": host["endpoint"],
            "host_id": "",
            "source": "default",
        },
        "principal": {"transport": "unix"},
        "account": "user",
        "config": {},
    })
elif cmd == "hosts":
    dump({
        "home": {"this_machine": True, "reached": True, "endpoint": host["endpoint"]},
        "hosts": host.get("hosts", []),
        "warnings": [],
    })
elif cmd == "client":
    dump({"clients": host["clients"]})
elif cmd == "do" or (len(filtered) >= 2 and filtered[1] == "do"):
    # Real `rex do` prints a banner to stderr when listening for events.
    # Writing to stderr catches regressions like passing Stdio::piped() to `.status()`.
    sys.stderr.write("listening: 2 handlers; Ctrl-C to stop\n")
    sys.stderr.flush()
    payload = None
    if "--args" in filtered:
        payload = json.loads(filtered[filtered.index("--args") + 1])
    if payload and payload.get("session_id"):
        host["session_id"] = payload["session_id"]
        state[server] = host
        with open(state_path, "w", encoding="utf-8") as fh:
            json.dump(state, fh)
    dump({"ok": True, "client_id": client})
else:
    sys.stderr.write("unsupported fake rex command: " + " ".join(filtered) + "\n")
    sys.exit(2)
"#;

struct EnvGuard {
    keys: Vec<(&'static str, Option<String>)>,
}

impl EnvGuard {
    fn set(pairs: &[(&'static str, String)]) -> Self {
        let mut keys = Vec::new();
        for (key, value) in pairs {
            keys.push((*key, std::env::var(key).ok()));
            std::env::set_var(key, value);
        }
        Self { keys }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        for (key, previous) in self.keys.drain(..) {
            match previous {
                Some(value) => std::env::set_var(key, value),
                None => std::env::remove_var(key),
            }
        }
    }
}

fn mac_client(fake: &FakeRex) -> RexClient {
    RexClient::new()
        .with_binary(fake.binary.to_string_lossy().to_string())
        .with_remotes(vec![tmux_session_manager::config::RexRemote {
            name: "studio".into(),
            server: "ssh://user@192.0.2.10".into(),
            timeout_ms: 750,
        }])
        .with_snapshot(None)
}

fn remote_client(fake: &FakeRex) -> RexClient {
    RexClient::new()
        .with_binary(fake.binary.to_string_lossy().to_string())
        .with_remotes(Vec::new())
        .with_snapshot(None)
}

fn names(sessions: &[tmux_session_manager::TmuxSession]) -> Vec<String> {
    sessions
        .iter()
        .map(|session| session.name.clone())
        .collect()
}

fn enter_mac(fake: &FakeRex) {
    std::env::set_var("FAKE_REX_MACHINE", "local");
    std::env::set_var("REX_SERVER", MAC_SERVER);
    std::env::remove_var("REX_CLIENT");
    std::env::set_var("REX_BLOCK", "block:mac");
    std::env::set_var("HOME", fake.dir.path().join("mac-home"));
    std::env::set_var("XDG_CACHE_HOME", fake.dir.path().join("mac-cache"));
    std::env::remove_var("MUX_REX_SNAPSHOT");
    std::env::remove_var("MUX_REX_HANDOFF");
}

fn enter_remote(fake: &FakeRex) {
    std::env::set_var("FAKE_REX_MACHINE", "remote");
    std::env::remove_var("REX_SERVER");
    std::env::remove_var("REX_CLIENT");
    std::env::set_var("REX_BLOCK", "block:remote");
    std::env::set_var("HOME", fake.dir.path().join("remote-home"));
    std::env::set_var("XDG_CACHE_HOME", fake.dir.path().join("remote-cache"));
    std::env::remove_var("MUX_REX_HANDOFF");
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn local_to_local_switch_still_preselects_the_previous_session() {
    let _lock = ENV_LOCK.lock().unwrap();
    let fake = FakeRex::new();
    let _env = EnvGuard::set(&[
        ("FAKE_REX_STATE", fake.state_path().display().to_string()),
        ("FAKE_REX_LOG", fake.log_path().display().to_string()),
    ]);
    enter_mac(&fake);

    let rex = mac_client(&fake);
    let before = rex.get_session_context().await.unwrap();
    assert!(names(&before.all_tmux_sessions).contains(&"dotfiles".into()));
    assert!(names(&before.all_tmux_sessions).contains(&"notes".into()));
    assert_eq!(before.current_session.as_deref(), Some("dotfiles"));

    rex.switch_session("notes").await.unwrap();
    let after = rex.get_session_context().await.unwrap();
    assert_eq!(after.current_session.as_deref(), Some("notes"));
    assert_eq!(after.previous_session.as_deref(), Some("dotfiles"));

    let plugin = RecentPlugin::new(std::sync::Arc::new(mac_client(&fake)));
    let rows = plugin.discover(&after).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].name, "dotfiles");
    assert_eq!(rows[0].priority, 0);
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn remote_reopen_lists_local_sessions_and_preselects_the_previous_one() {
    let _lock = ENV_LOCK.lock().unwrap();
    let fake = FakeRex::new();
    let _env = EnvGuard::set(&[
        ("FAKE_REX_STATE", fake.state_path().display().to_string()),
        ("FAKE_REX_LOG", fake.log_path().display().to_string()),
    ]);
    enter_mac(&fake);

    let rex = mac_client(&fake);
    rex.switch_session("remote-console (remote:studio)")
        .await
        .unwrap();

    enter_remote(&fake);
    std::env::set_var("MUX_REX_SNAPSHOT", SNAPSHOT);
    let remote = remote_client(&fake);
    let context = remote.get_session_context().await.unwrap();
    let listed = names(&context.all_tmux_sessions);
    assert!(
        listed.iter().any(|name| name == "dotfiles"),
        "local session missing after remote reopen: {listed:?}"
    );
    assert!(
        listed.iter().any(|name| name == "notes"),
        "local sessions missing after remote reopen: {listed:?}"
    );
    assert!(
        listed.iter().any(|name| name == "quick-terminal"),
        "local sessions missing after remote reopen: {listed:?}"
    );
    assert_eq!(context.previous_session.as_deref(), Some("dotfiles"));
    assert!(
        context
            .current_session
            .as_deref()
            .is_some_and(|name| name.starts_with("remote-console (remote:")),
        "current remote session: {:?}",
        context.current_session
    );
    assert!(
        listed
            .iter()
            .any(|name| name.starts_with("remote-build (remote:")),
        "remote rows missing: {listed:?}"
    );
    let refreshed = remote.get_remote_sessions().await.unwrap();
    assert!(
        names(&refreshed)
            .iter()
            .any(|name| name.starts_with("remote-console (remote:")),
        "snapshot remote refresh dropped current-host rows: {:?}",
        names(&refreshed)
    );
    assert_eq!(remote.get_session_path("dotfiles").await.unwrap(), None);

    let plugin = RecentPlugin::new(std::sync::Arc::new(remote_client(&fake)));
    let rows = plugin.discover(&context).await.unwrap();
    assert_eq!(rows[0].name, "dotfiles");
    assert_eq!(rows[0].priority, 0);

    std::env::set_var("MUX_REX_HANDOFF", "osc-title");
    fs::write(fake.log_path(), "").unwrap();
    remote.switch_session("dotfiles").await.unwrap();
    let log = fs::read_to_string(fake.log_path()).unwrap();
    assert!(
        !log.contains("session.select"),
        "a local choice from the remote picker must be handed back to the Mac client: {log}"
    );
    std::env::remove_var("MUX_REX_HANDOFF");

    remote
        .switch_session(
            context
                .all_tmux_sessions
                .iter()
                .find(|session| session.name.starts_with("remote-build (remote:"))
                .unwrap()
                .name
                .as_str(),
        )
        .await
        .unwrap();
    let log = fs::read_to_string(fake.log_path()).unwrap();
    assert!(
        log.contains("session.select"),
        "remote-to-remote switching must still select on the remote server: {log}"
    );
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn unix_socket_remote_without_snapshot_lists_no_local_sessions() {
    let _lock = ENV_LOCK.lock().unwrap();
    let fake = FakeRex::new();
    let _env = EnvGuard::set(&[
        ("FAKE_REX_STATE", fake.state_path().display().to_string()),
        ("FAKE_REX_LOG", fake.log_path().display().to_string()),
    ]);
    enter_remote(&fake);
    std::env::remove_var("MUX_REX_SNAPSHOT");

    let remote = remote_client(&fake);
    let context = remote.get_session_context().await.unwrap();
    let listed = names(&context.all_tmux_sessions);
    assert!(
        !listed
            .iter()
            .any(|name| name == "dotfiles" || name == "notes" || name == "quick-terminal"),
        "unix-socket remote context without a snapshot must not invent local rows: {listed:?}"
    );
    assert!(
        listed.iter().any(|name| name.contains("remote-console")),
        "remote sessions should still list: {listed:?}"
    );
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn corrupt_or_oversized_snapshot_falls_back_without_local_rows() {
    let _lock = ENV_LOCK.lock().unwrap();
    let fake = FakeRex::new();
    let _env = EnvGuard::set(&[("FAKE_REX_STATE", fake.state_path().display().to_string())]);
    enter_remote(&fake);

    std::env::set_var("MUX_REX_SNAPSHOT", "{not json");
    let corrupt = remote_client(&fake);
    let diagnostics = corrupt.context_diagnostics().await;
    assert!(
        diagnostics.contains("snapshot error:") && !diagnostics.contains("snapshot error: none"),
        "{diagnostics}"
    );
    let listed = names(
        &corrupt
            .get_session_context()
            .await
            .unwrap()
            .all_tmux_sessions,
    );
    assert!(!listed.iter().any(|name| name == "dotfiles"), "{listed:?}");

    let oversized = format!(
        "{{\"host_id\":\"mac-host\",\"sessions\":[],\"pad\":\"{}\"}}",
        "x".repeat(70_000)
    );
    std::env::set_var("MUX_REX_SNAPSHOT", &oversized);
    let huge = remote_client(&fake);
    let diagnostics = huge.context_diagnostics().await;
    assert!(diagnostics.contains("larger"), "{diagnostics}");
    let listed = names(&huge.get_session_context().await.unwrap().all_tmux_sessions);
    assert!(!listed.iter().any(|name| name == "dotfiles"), "{listed:?}");
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn remote_home_and_empty_hosts_do_not_reveal_mac_sessions() {
    let _lock = ENV_LOCK.lock().unwrap();
    let fake = FakeRex::new();
    let _env = EnvGuard::set(&[
        ("FAKE_REX_STATE", fake.state_path().display().to_string()),
        ("FAKE_REX_LOG", fake.log_path().display().to_string()),
    ]);
    enter_remote(&fake);
    std::env::remove_var("MUX_REX_SNAPSHOT");

    let remote = remote_client(&fake);
    let listed = names(
        &remote
            .get_session_context()
            .await
            .unwrap()
            .all_tmux_sessions,
    );
    assert!(!listed.iter().any(|name| name == "dotfiles"), "{listed:?}");

    let log = fs::read_to_string(fake.log_path()).unwrap();
    assert!(
        !log.contains("\"home\""),
        "without a snapshot the remote picker must not treat rex home as the Mac: {log}"
    );
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn remote_to_local_reopen_preselects_the_previous_remote_session() {
    let _lock = ENV_LOCK.lock().unwrap();
    let fake = FakeRex::new();
    let _env = EnvGuard::set(&[
        ("FAKE_REX_STATE", fake.state_path().display().to_string()),
        (
            "XDG_CACHE_HOME",
            fake.dir.path().join("mac-cache").display().to_string(),
        ),
    ]);
    enter_mac(&fake);

    let rex = mac_client(&fake);
    rex.switch_session("remote-console (remote:studio)")
        .await
        .unwrap();

    enter_remote(&fake);
    std::env::set_var("MUX_REX_SNAPSHOT", SNAPSHOT);
    std::env::set_var("MUX_REX_HANDOFF", "osc-title");
    let remote = remote_client(&fake);
    remote.switch_session("dotfiles").await.unwrap();
    std::env::remove_var("MUX_REX_HANDOFF");

    // The Mac watcher performs the local select after reading the OSC title event.
    let mut state: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(fake.state_path()).unwrap()).unwrap();
    state["local"]["session_id"] = serde_json::json!("session:local-a");
    fs::write(fake.state_path(), serde_json::to_string(&state).unwrap()).unwrap();

    enter_mac(&fake);
    let local = mac_client(&fake);
    let context = local.get_session_context().await.unwrap();
    assert_eq!(context.current_session.as_deref(), Some("dotfiles"));
    assert!(names(&context.all_tmux_sessions).contains(&"notes".into()));
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn rex_handoff_snapshot_subcommand_captures_local_sessions() {
    let _lock = ENV_LOCK.lock().unwrap();
    let fake = FakeRex::new();
    let _env = EnvGuard::set(&[
        ("FAKE_REX_STATE", fake.state_path().display().to_string()),
        ("FAKE_REX_MACHINE", "local".to_string()),
    ]);
    let mux = PathBuf::from(env!("CARGO_BIN_EXE_mux-session-manager"));
    let output = std::process::Command::new(&mux)
        .args([
            "rex-handoff",
            "snapshot",
            "--remote-host",
            "waffle-house",
            "--previous-session",
            "dotfiles",
            "--rex-bin",
            &fake.binary.display().to_string(),
        ])
        .env("REX_SERVER", "ssh://should-be-cleared")
        .output()
        .expect("run rex-handoff snapshot");
    assert!(
        output.status.success(),
        "snapshot command failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let snapshot: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(snapshot["host_id"], "mac-host");
    assert_eq!(snapshot["previous_session"], "dotfiles");
    assert_eq!(snapshot["remote_host"], "waffle-house");
    assert_eq!(snapshot["sessions"].as_array().unwrap().len(), 3);
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn rex_handoff_watch_subcommand_invokes_rex_do_with_embedded_lua() {
    let _lock = ENV_LOCK.lock().unwrap();
    let fake = FakeRex::new();
    let _env = EnvGuard::set(&[
        ("FAKE_REX_STATE", fake.state_path().display().to_string()),
        ("FAKE_REX_LOG", fake.log_path().display().to_string()),
    ]);
    let mux = PathBuf::from(env!("CARGO_BIN_EXE_mux-session-manager"));
    let output = std::process::Command::new(&mux)
        .args([
            "rex-handoff",
            "watch",
            "--server",
            "ssh://user@192.0.2.10",
            "--session",
            "session:remote-a",
            "--block",
            "block:picker-1",
            "--layer",
            "layer:picker-1",
            "--client",
            "client:mac-app",
            "--for",
            "30s",
            "--rex-bin",
            &fake.binary.display().to_string(),
        ])
        .env("REX_SERVER", "ssh://should-be-cleared")
        .output()
        .expect("run rex-handoff watch");
    assert!(
        output.status.success(),
        "watch command failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let log = fs::read_to_string(fake.log_path()).unwrap();
    let entry: serde_json::Value = serde_json::from_str(log.lines().last().unwrap()).unwrap();
    assert_eq!(entry["server_flag"], "ssh://user@192.0.2.10");
    assert!(entry["env"].is_null(), "REX_SERVER must be cleared: {entry}");
    let args: Vec<&str> = entry["args"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(serde_json::Value::as_str)
        .collect();
    assert!(args.contains(&"do"), "{args:?}");
    assert!(args.contains(&"session:remote-a"), "{args:?}");
    assert!(args.contains(&"30s"), "{args:?}");
    assert!(args.contains(&"-e"), "{args:?}");
    let args_idx = args.iter().position(|arg| *arg == "--args").unwrap();
    let parsed_args: serde_json::Value = serde_json::from_str(args[args_idx + 1]).unwrap();
    assert_eq!(parsed_args["block_id"], "block:picker-1");
    assert_eq!(parsed_args["layer_id"], "layer:picker-1");
    assert_eq!(parsed_args["client_id"], "client:mac-app");
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn snapshot_remote_host_avoids_raw_unix_socket_label_and_caches_whoami() {
    let _lock = ENV_LOCK.lock().unwrap();
    let fake = FakeRex::new();
    let _env = EnvGuard::set(&[
        ("FAKE_REX_STATE", fake.state_path().display().to_string()),
        ("FAKE_REX_LOG", fake.log_path().display().to_string()),
    ]);
    let mut state: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(fake.state_path()).unwrap()).unwrap();
    state["remote"]["dns_name"] = serde_json::json!("");
    fs::write(fake.state_path(), serde_json::to_string(&state).unwrap()).unwrap();

    enter_remote(&fake);
    std::env::set_var(
        "MUX_REX_SNAPSHOT",
        r#"{"host_id":"mac-host","previous_session":"dotfiles","remote_host":"waffle-house","sessions":[{"session_id":"session:local-a","label":"dotfiles"},{"session_id":"session:local-c","label":"notes"}]}"#,
    );
    std::env::set_var("MUX_REX_HANDOFF", "osc-title");

    let remote = remote_client(&fake);
    let context = remote.get_session_context().await.unwrap();
    let listed = names(&context.all_tmux_sessions);
    assert!(
        listed.contains(&"remote-console (remote:waffle-house)".to_string()),
        "expected snapshot remote_host fallback instead of unix socket: {listed:?}"
    );
    assert!(remote.switch_needs_feedback("dotfiles"));
    assert!(remote.switch_waits_for_close("dotfiles"));

    fs::write(fake.log_path(), "").unwrap();
    assert_eq!(remote.get_session_path("dotfiles").await.unwrap(), None);
    assert_eq!(remote.get_session_path("notes").await.unwrap(), None);
    let log = fs::read_to_string(fake.log_path()).unwrap();
    assert!(
        !log.contains("\"whoami\""),
        "cached whoami should prevent repeated rex whoami spawns: {log}"
    );
    std::env::remove_var("MUX_REX_HANDOFF");
}
