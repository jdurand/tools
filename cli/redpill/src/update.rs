//! `redpill update` / `--check`, plus the quiet cached update notice on exit.

use crate::cli::InvokedAs;
use cli_update::{
    bad_current_version, cache_dir, check_message, check_path, choose, current_exe,
    env_disables_update_check, install_release, latest_release, now_secs, read_cache, save_check,
    CachedView, CheckCache, Choice, Release, ReleaseClient, Tool, Version, GITHUB_API,
};
use std::io::{IsTerminal, Write};
use std::path::PathBuf;

pub const TOOL: Tool = Tool {
    name: "redpill",
    tag_prefix: "redpill-v",
    binary: "redpill",
    owner: "jdurand",
    repo: "tools",
    user_agent: concat!("redpill/", env!("CARGO_PKG_VERSION")),
    example_version: "0.1.0",
};

pub const ALIASES: &[&str] = &["matrix-nap", "powernap"];
const CACHE_APP: &str = "redpill";
const CACHE_OVERRIDE: &str = "REDPILL_CACHE_DIR";
const OPT_OUT: &str = "REDPILL_NO_UPDATE_CHECK";
const API_OVERRIDE: &str = "REDPILL_GITHUB_API";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateRequest {
    pub check: bool,
    pub version: Option<String>,
    pub force: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateCommand {
    Run(UpdateRequest),
    Help,
}

pub fn invoked_name() -> &'static str {
    let raw = std::env::args().next().unwrap_or_default();
    InvokedAs::from_arg0(&raw).as_str()
}

pub fn parse_update(argv: &[String]) -> Option<Result<UpdateCommand, String>> {
    // `update` / `upgrade` is a subcommand only as the first argument.
    match argv.get(1).map(String::as_str) {
        Some("update" | "upgrade") => Some(parse_update_flags(&argv[2..])),
        _ => None,
    }
}

fn parse_update_flags(args: &[String]) -> Result<UpdateCommand, String> {
    let mut check = false;
    let mut version = None;
    let mut force = false;
    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--check" => check = true,
            "--force" => force = true,
            "--version" => {
                i += 1;
                let Some(v) = args.get(i) else {
                    return Err("--version needs a value (0.1.0 or redpill-v0.1.0)".into());
                };
                version = Some(v.clone());
            }
            other if other.starts_with("--version=") => {
                version = Some(other["--version=".len()..].to_string());
            }
            "-h" | "--help" => return Ok(UpdateCommand::Help),
            other => return Err(format!("unknown update option: {other}")),
        }
        i += 1;
    }
    Ok(UpdateCommand::Run(UpdateRequest {
        check,
        version,
        force,
    }))
}

pub fn help_text() -> String {
    format!(
        "usage: {} update [--check] [--version VER] [--force]\n\n\
         Download and install a redpill release from GitHub. The public jdurand/tools\n\
         repo needs no token. --check prints the running and latest versions.\n\
         Set {OPT_OUT}=1 to hide the exit notice.",
        invoked_name()
    )
}

pub fn run_update(req: UpdateRequest) -> i32 {
    match run_update_inner(req) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("{}: {e}", invoked_name());
            e.exit_code()
        }
    }
}

fn run_update_inner(req: UpdateRequest) -> cli_update::Result<i32> {
    let current = Version::parse(env!("CARGO_PKG_VERSION"))
        .ok_or_else(|| bad_current_version(&TOOL, env!("CARGO_PKG_VERSION")))?;
    let want = match req.version.as_deref() {
        Some(v) => Some(Version::parse_request(v, TOOL.tag_prefix).ok_or_else(|| {
            cli_update::Error::Invalid(format!(
                "version {v} isn't a release (use 0.1.0 or redpill-v0.1.0). Nothing was installed"
            ))
        })?),
        None => None,
    };
    let client = ReleaseClient::new(TOOL, &api_base())?;
    let releases = match client.list() {
        Ok(releases) => releases,
        Err(e) => {
            record_failed_check();
            return Err(e);
        }
    };
    remember(&releases);
    if req.check {
        println!(
            "{}",
            check_message(&TOOL, &current, &releases, want.as_ref())?
        );
        return Ok(0);
    }
    match choose(&TOOL, &current, &releases, want.as_ref(), req.force)? {
        Choice::UpToDate { current, latest } => {
            println!(
                "{} {current} is up to date (latest {latest})",
                invoked_name()
            );
            Ok(0)
        }
        Choice::AlreadyRunning { version } => {
            println!(
                "{} {version} is already installed (pass --force to reinstall)",
                invoked_name()
            );
            Ok(0)
        }
        Choice::Install(release) => {
            let dest = install_dest()?;
            println!(
                "Updating {} {current} → {}",
                invoked_name(),
                release.version
            );
            install_release(&client, &release, &dest, ALIASES, &mut |stage| {
                println!("{stage}")
            })?;
            println!(
                "Installed {} {} at {}",
                TOOL.name,
                release.version,
                dest.display()
            );
            if crate::screensaver::is_installed() {
                println!(
                    "Hint: run `{} screensaver update` to update your installed OS screensaver.",
                    invoked_name()
                );
            }
            Ok(0)
        }
    }
}

fn install_dest() -> cli_update::Result<PathBuf> {
    let exe = current_exe()?;
    let dir = exe.parent().unwrap_or(exe.as_path());
    let primary = dir.join(TOOL.binary);
    if primary.exists() {
        Ok(primary)
    } else {
        Ok(exe)
    }
}

fn cache_directory() -> Option<PathBuf> {
    cache_dir(
        CACHE_APP,
        CACHE_OVERRIDE,
        &|k| std::env::var(k).ok(),
        cfg!(target_os = "macos"),
    )
}

fn api_base() -> String {
    std::env::var(API_OVERRIDE)
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| GITHUB_API.to_string())
}

fn remember(releases: &[Release]) {
    let now = now_secs();
    let current = env!("CARGO_PKG_VERSION");
    let cache = match latest_release(&TOOL, releases) {
        Ok(latest) => cache_from_latest(current, latest, now),
        Err(_) => quiet_check(now, current),
    };
    write_check(&cache);
}

fn cache_from_latest(current: &str, latest: &Release, now: i64) -> CheckCache {
    let update_available = Version::parse(current)
        .map(|c| latest.version > c)
        .unwrap_or(false);
    CheckCache {
        checked_at: now,
        current: current.to_string(),
        latest: latest.version.to_string(),
        tag: latest.tag.clone(),
        notes: latest.notes.clone(),
        update_available,
    }
}

fn quiet_check(now: i64, current: &str) -> CheckCache {
    CheckCache {
        checked_at: now,
        current: current.to_string(),
        latest: current.to_string(),
        tag: String::new(),
        notes: String::new(),
        update_available: false,
    }
}

fn write_check(cache: &CheckCache) {
    let Some(dir) = cache_directory() else {
        return;
    };
    let _ = std::fs::create_dir_all(&dir);
    let _ = save_check(&check_path(&dir), cache);
}

fn record_failed_check() {
    let Some(dir) = cache_directory() else {
        return;
    };
    let now = now_secs();
    let current = env!("CARGO_PKG_VERSION");
    if !matches!(
        read_cache(&check_path(&dir), now, current),
        CachedView::Stale
    ) {
        return;
    }
    write_check(&quiet_check(now, current));
}

pub fn notice_line(current: &str, latest: &str) -> String {
    format!(
        "{} {current}: {latest} is available — run `{} update`",
        invoked_name(),
        invoked_name()
    )
}

/// Cache-only notice printed after exit. A stale cache starts a detached
/// background refresh and prints nothing.
pub fn print_cached_notice() {
    if env_disables_update_check(std::env::var(OPT_OUT).ok().as_deref()) {
        return;
    }
    if !std::io::stderr().is_terminal() {
        return;
    }
    let Some(dir) = cache_directory() else {
        return;
    };
    match read_cache(&check_path(&dir), now_secs(), env!("CARGO_PKG_VERSION")) {
        CachedView::Update(info) => {
            let mut err = std::io::stderr().lock();
            let _ = writeln!(
                err,
                "{}",
                notice_line(env!("CARGO_PKG_VERSION"), &info.version)
            );
        }
        CachedView::Current => {}
        CachedView::Stale => spawn_refresh(),
    }
}

fn spawn_refresh() {
    let Ok(exe) = current_exe() else {
        return;
    };
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("update")
        .arg("--check")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let _ = cmd.spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_update_and_upgrade() {
        let UpdateCommand::Run(req) =
            parse_update(&["redpill".into(), "update".into(), "--check".into()])
                .unwrap()
                .unwrap()
        else {
            panic!("expected update request");
        };
        assert!(req.check);

        let UpdateCommand::Run(req) = parse_update(&[
            "matrix-nap".into(),
            "upgrade".into(),
            "--version".into(),
            "redpill-v0.1.0".into(),
            "--force".into(),
        ])
        .unwrap()
        .unwrap() else {
            panic!("expected update request");
        };
        assert_eq!(req.version.as_deref(), Some("redpill-v0.1.0"));
        assert!(req.force);

        assert_eq!(
            parse_update(&["redpill".into(), "update".into(), "--help".into()]),
            Some(Ok(UpdateCommand::Help))
        );
        assert!(parse_update(&["redpill".into(), "--help".into()]).is_none());
        assert!(parse_update(&["redpill".into()]).is_none());
        assert!(parse_update(&["redpill".into(), "--help".into(), "update".into()]).is_none());
    }
}
