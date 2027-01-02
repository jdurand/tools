//! `redpill screensaver <install|update|fix|status|uninstall>`
//!
//! Installs, updates, diagnoses, and repairs:
//! - macOS: native `Redpill.saver` bundle (`~/Library/Screen Savers/Redpill.saver`)
//!   backed by the Rust Matrix engine (`libredpill.a`) + thin Swift `ScreenSaverView`.
//! - Linux: `~/.local/bin/redpill-screensaver` fullscreen terminal launcher +
//!   `~/.config/redpill/screensaver.conf` for Hyprland (`hypridle`) / Omarchy / Wayland.

use crate::cli::InvokedAs;
use crate::update::TOOL;
use cli_update::{latest_release, verify_sha256, Release, ReleaseClient, Version, SUMS_NAME};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub const MACOS_SAVER_BUNDLE: &str = "Redpill.saver";
pub const MACOS_SAVER_DOMAIN: &str = "com.jdurand.redpill.saver";
pub const MACOS_SAVER_ASSET_SUFFIX: &str = "macos-screensaver.tar.gz";
pub const DEFAULT_FONT_SIZE: u8 = 22;
pub const DEFAULT_SPEED: u8 = 7;
pub const MIN_FONT_SIZE: u8 = 14;
pub const MAX_FONT_SIZE: u8 = 36;

const VALID_SAVER_COLORS: &[&str] = &[
    "green", "cyan", "magenta", "blue", "red", "yellow", "white", "rainbow",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScreensaverAction {
    Install,
    Update,
    Fix,
    Status,
    Uninstall,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreensaverRequest {
    pub action: ScreensaverAction,
    pub from_source: bool,
    pub force: bool,
    pub version: Option<String>,
    pub color: Option<String>,
    pub font_size: Option<u8>,
    pub speed: Option<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScreensaverCommand {
    Run(ScreensaverRequest),
    Help,
}

pub fn parse_screensaver(argv: &[String]) -> Option<Result<ScreensaverCommand, String>> {
    match argv.get(1).map(String::as_str) {
        Some("screensaver") => Some(parse_screensaver_args(&argv[2..])),
        _ => None,
    }
}

fn parse_screensaver_args(args: &[String]) -> Result<ScreensaverCommand, String> {
    let Some(first) = args.first().map(String::as_str) else {
        return Ok(ScreensaverCommand::Help);
    };
    if matches!(first, "-h" | "--help" | "help") {
        return Ok(ScreensaverCommand::Help);
    }

    let action = match first {
        "install" => ScreensaverAction::Install,
        "update" | "upgrade" => ScreensaverAction::Update,
        "fix" | "repair" => ScreensaverAction::Fix,
        "status" => ScreensaverAction::Status,
        "uninstall" | "remove" => ScreensaverAction::Uninstall,
        other => {
            return Err(format!(
                "unknown screensaver subcommand '{other}' (expected install, update, fix, status, or uninstall)"
            ));
        }
    };

    let mut from_source = false;
    let mut force = false;
    let mut version = None;
    let mut color = None;
    let mut font_size = None;
    let mut speed = None;

    let mut i = 1usize;
    while i < args.len() {
        let arg = args[i].as_str();
        match arg {
            "-h" | "--help" => return Ok(ScreensaverCommand::Help),
            "--from-source" | "--source" => from_source = true,
            "--force" => force = true,
            "--version" => {
                i += 1;
                let Some(v) = args.get(i) else {
                    return Err("--version needs a value (e.g. 0.5.0 or redpill-v0.5.0)".into());
                };
                version = Some(v.clone());
            }
            other if other.starts_with("--version=") => {
                version = Some(other["--version=".len()..].to_string());
            }
            "-C" | "--color" => {
                i += 1;
                let Some(c) = args.get(i) else {
                    return Err("--color needs a value".into());
                };
                color = Some(validate_saver_color(c)?);
            }
            other if other.starts_with("--color=") => {
                color = Some(validate_saver_color(&other["--color=".len()..])?);
            }
            "--font-size" => {
                i += 1;
                let Some(sz) = args.get(i) else {
                    return Err("--font-size needs a value (14-36)".into());
                };
                font_size = Some(validate_font_size(sz)?);
            }
            other if other.starts_with("--font-size=") => {
                font_size = Some(validate_font_size(&other["--font-size=".len()..])?);
            }
            "-u" | "--speed" => {
                i += 1;
                let Some(sp) = args.get(i) else {
                    return Err("--speed needs a value (0-10)".into());
                };
                speed = Some(validate_speed(sp)?);
            }
            other if other.starts_with("--speed=") => {
                speed = Some(validate_speed(&other["--speed=".len()..])?);
            }
            other => return Err(format!("unknown screensaver option: {other}")),
        }
        i += 1;
    }

    Ok(ScreensaverCommand::Run(ScreensaverRequest {
        action,
        from_source,
        force,
        version,
        color,
        font_size,
        speed,
    }))
}

fn validate_saver_color(raw: &str) -> Result<String, String> {
    let lower = raw.trim().to_ascii_lowercase();
    if VALID_SAVER_COLORS.contains(&lower.as_str()) {
        Ok(lower)
    } else {
        Err(format!(
            "invalid screensaver color '{raw}' (expected one of: {})",
            VALID_SAVER_COLORS.join(", ")
        ))
    }
}

fn validate_font_size(raw: &str) -> Result<u8, String> {
    let parsed: u8 = raw.trim().parse().map_err(|_| {
        format!("invalid screensaver font size '{raw}' (expected {MIN_FONT_SIZE}-{MAX_FONT_SIZE})")
    })?;
    if (MIN_FONT_SIZE..=MAX_FONT_SIZE).contains(&parsed) {
        Ok(parsed)
    } else {
        Err(format!(
            "invalid screensaver font size '{raw}' (expected {MIN_FONT_SIZE}-{MAX_FONT_SIZE})"
        ))
    }
}

fn validate_speed(raw: &str) -> Result<u8, String> {
    let parsed: u8 = raw
        .trim()
        .parse()
        .map_err(|_| format!("invalid speed '{raw}' (expected 0-10)"))?;
    if parsed <= 10 {
        Ok(parsed)
    } else {
        Err(format!("invalid speed '{raw}' (expected 0-10)"))
    }
}

pub fn help_text(invoked: InvokedAs) -> String {
    let name = invoked.as_str();
    format!(
        "{name} screensaver — Install, update, and repair the native OS screensaver\n\n\
         USAGE:\n  \
           {name} screensaver install [options]\n  \
           {name} screensaver update [options]\n  \
           {name} screensaver fix [--from-source]\n  \
           {name} screensaver status\n  \
           {name} screensaver uninstall\n\n\
         OPTIONS:\n  \
           --color <color>       Set screensaver color: green, cyan, magenta, blue, red,\n                        \
                                 yellow, white, rainbow (macOS also supports System Settings → Options)\n  \
           --font-size <14-36>   Set default font size in pt (default: {DEFAULT_FONT_SIZE})\n  \
           --speed <0-10>        Set scroll speed 0-10 (default: {DEFAULT_SPEED})\n  \
           --from-source         Build Redpill.saver locally from a repo checkout (macOS)\n  \
           --version <ver>       Install a specific GitHub Release version (macOS)\n  \
           --force               Reinstall even if already up to date\n  \
           -h, --help            Show this help message and exit\n\n\
         PLATFORMS:\n  \
           macOS:  Installs ~/Library/Screen Savers/Redpill.saver (Rust engine + thin Swift\n          \
                   ScreenSaverView), ad-hoc signs it, clears quarantine, and refreshes\n          \
                   legacyScreenSaver so System Settings loads it immediately.\n  \
           Linux:  Installs ~/.local/bin/redpill-screensaver and ~/.config/redpill/screensaver.conf\n          \
                   for Hyprland (hypridle), Omarchy, and Wayland fullscreen terminal launchers."
    )
}

pub fn macos_saver_asset_name(version: &str) -> String {
    format!("{}{version}-{MACOS_SAVER_ASSET_SUFFIX}", TOOL.tag_prefix)
}

pub fn macos_saver_install_dir() -> Option<PathBuf> {
    dirs::home_dir().map(|h| h.join("Library/Screen Savers"))
}

pub fn macos_saver_path() -> Option<PathBuf> {
    macos_saver_install_dir().map(|d| d.join(MACOS_SAVER_BUNDLE))
}

pub fn linux_launcher_path() -> Option<PathBuf> {
    if let Ok(xdg_bin) = std::env::var("XDG_BIN_HOME") {
        let trimmed = xdg_bin.trim();
        if !trimmed.is_empty() {
            return Some(PathBuf::from(trimmed).join("redpill-screensaver"));
        }
    }
    dirs::home_dir().map(|h| h.join(".local/bin/redpill-screensaver"))
}

pub fn linux_config_path() -> Option<PathBuf> {
    if let Ok(xdg_cfg) = std::env::var("XDG_CONFIG_HOME") {
        let trimmed = xdg_cfg.trim();
        if !trimmed.is_empty() {
            return Some(PathBuf::from(trimmed).join("redpill/screensaver.conf"));
        }
    }
    dirs::home_dir().map(|h| h.join(".config/redpill/screensaver.conf"))
}

pub fn is_installed() -> bool {
    if cfg!(target_os = "macos") {
        macos_saver_path().is_some_and(|p| p.exists())
    } else if cfg!(target_os = "linux") {
        linux_launcher_path().is_some_and(|p| p.exists())
    } else {
        false
    }
}

pub fn run_screensaver(invoked: InvokedAs, req: ScreensaverRequest) -> i32 {
    let res = if cfg!(target_os = "macos") {
        run_macos(req)
    } else if cfg!(target_os = "linux") {
        run_linux(req)
    } else {
        Err("OS screensaver integration is currently supported on macOS and Linux".into())
    };
    match res {
        Ok(()) => 0,
        Err(msg) => {
            eprintln!("{}: {msg}", invoked.as_str());
            1
        }
    }
}

fn api_base() -> String {
    std::env::var("REDPILL_GITHUB_API")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| cli_update::GITHUB_API.to_string())
}

// ---------------------------------------------------------------------------
// macOS Redpill.saver management
// ---------------------------------------------------------------------------

fn find_local_build_script() -> Option<PathBuf> {
    if let Ok(override_path) = std::env::var("REDPILL_SAVER_BUILD_SCRIPT") {
        let p = PathBuf::from(override_path.trim());
        if p.is_file() {
            return Some(p);
        }
    }
    let candidates = [
        PathBuf::from("cli/redpill/saver/build.sh"),
        PathBuf::from("saver/build.sh"),
    ];
    for c in candidates {
        if c.is_file() {
            return Some(c);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        let mut dir = exe.parent();
        for _ in 0..5 {
            let Some(cur) = dir else { break };
            for rel in ["saver/build.sh", "cli/redpill/saver/build.sh"] {
                let candidate = cur.join(rel);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
            dir = cur.parent();
        }
    }
    None
}

fn read_bundle_version(bundle: &Path) -> Option<String> {
    let plist = bundle.join("Contents/Info.plist");
    let raw = fs::read_to_string(plist).ok()?;
    parse_plist_short_version(&raw)
}

fn parse_plist_short_version(plist_xml: &str) -> Option<String> {
    let key = "<key>CFBundleShortVersionString</key>";
    let idx = plist_xml.find(key)?;
    let rest = &plist_xml[idx + key.len()..];
    let start = rest.find("<string>")? + "<string>".len();
    let end = rest[start..].find("</string>")?;
    let version = rest[start..start + end].trim();
    if version.is_empty() {
        None
    } else {
        Some(version.to_string())
    }
}

fn validate_bundle_structure(bundle: &Path) -> Result<(), String> {
    let plist = bundle.join("Contents/Info.plist");
    let bin = bundle.join("Contents/MacOS/Redpill");
    if !plist.is_file() {
        return Err(format!("missing {}", plist.display()));
    }
    if !bin.is_file() {
        return Err(format!("missing {}", bin.display()));
    }
    Ok(())
}

fn run_command_status(cmd: &str, args: &[&str]) -> bool {
    Command::new(cmd)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn clear_quarantine(bundle: &Path) {
    let path_str = bundle.to_string_lossy();
    let _ = run_command_status("xattr", &["-dr", "com.apple.quarantine", &path_str]);
}

fn has_quarantine(bundle: &Path) -> bool {
    let path_str = bundle.to_string_lossy();
    run_command_status("xattr", &["-p", "com.apple.quarantine", &path_str])
}

fn adhoc_codesign(bundle: &Path) -> Result<(), String> {
    let path_str = bundle.to_string_lossy();
    let out = Command::new("codesign")
        .args(["--force", "--deep", "--sign", "-", &path_str])
        .output()
        .map_err(|e| format!("failed to run codesign: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(format!("codesign failed: {err}"));
    }
    verify_codesign(bundle)
}

fn verify_codesign(bundle: &Path) -> Result<(), String> {
    let path_str = bundle.to_string_lossy();
    let out = Command::new("codesign")
        .args(["--verify", "--deep", "--strict", &path_str])
        .output()
        .map_err(|e| format!("failed to run codesign --verify: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(format!("invalid code signature: {err}"))
    }
}

fn check_host_arch_slice(bundle: &Path) -> Result<String, String> {
    let bin = bundle.join("Contents/MacOS/Redpill");
    let out = Command::new("lipo")
        .args(["-info", &bin.to_string_lossy()])
        .output()
        .map_err(|e| format!("failed to inspect architectures with lipo: {e}"))?;
    if !out.status.success() {
        return Err("lipo could not inspect Redpill.saver binary".into());
    }
    let info = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let want = if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "x86_64"
    };
    if info.contains(want) {
        Ok(info)
    } else {
        Err(format!(
            "Redpill.saver binary does not contain {want} slice ({info})"
        ))
    }
}

fn refresh_macos_screensaver_cache() {
    for proc_name in ["legacyScreenSaver", "WallpaperAgent", "cfprefsd"] {
        let _ = run_command_status("killall", &[proc_name]);
    }
}

fn apply_macos_defaults(color: Option<&str>, font_size: Option<u8>, speed: Option<u8>) {
    if color.is_none() && font_size.is_none() && speed.is_none() {
        return;
    }
    if let Some(c) = color {
        let _ = run_command_status(
            "defaults",
            &[
                "-currentHost",
                "write",
                MACOS_SAVER_DOMAIN,
                "color",
                "-string",
                c,
            ],
        );
    }
    if let Some(sz) = font_size {
        let sz_s = sz.to_string();
        let _ = run_command_status(
            "defaults",
            &[
                "-currentHost",
                "write",
                MACOS_SAVER_DOMAIN,
                "fontSize",
                "-int",
                &sz_s,
            ],
        );
    }
    if let Some(sp) = speed {
        let sp_s = sp.to_string();
        let _ = run_command_status(
            "defaults",
            &[
                "-currentHost",
                "write",
                MACOS_SAVER_DOMAIN,
                "speed",
                "-int",
                &sp_s,
            ],
        );
    }
}

fn install_bundle_atomically(staged_bundle: &Path, dest: &Path) -> Result<(), String> {
    validate_bundle_structure(staged_bundle)?;
    clear_quarantine(staged_bundle);
    adhoc_codesign(staged_bundle)?;

    let parent = dest
        .parent()
        .ok_or_else(|| "invalid screensaver install path".to_string())?;
    fs::create_dir_all(parent)
        .map_err(|e| format!("could not create {}: {e}", parent.display()))?;

    let tmp_dest = parent.join(format!(".{MACOS_SAVER_BUNDLE}.new.{}", std::process::id()));
    let backup = parent.join(format!(".{MACOS_SAVER_BUNDLE}.prev.{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp_dest);
    let _ = fs::remove_dir_all(&backup);

    let copy_status = Command::new("cp")
        .args([
            "-R",
            &staged_bundle.to_string_lossy(),
            &tmp_dest.to_string_lossy(),
        ])
        .status()
        .map_err(|e| format!("failed to copy bundle: {e}"))?;
    if !copy_status.success() {
        let _ = fs::remove_dir_all(&tmp_dest);
        return Err("failed to stage Redpill.saver".into());
    }

    let had_existing = dest.exists();
    if had_existing {
        if let Err(e) = fs::rename(dest, &backup) {
            let _ = fs::remove_dir_all(&tmp_dest);
            return Err(format!(
                "could not back up existing {}: {e}",
                dest.display()
            ));
        }
    }

    if let Err(e) = fs::rename(&tmp_dest, dest) {
        if had_existing {
            let _ = fs::rename(&backup, dest);
        }
        let _ = fs::remove_dir_all(&tmp_dest);
        return Err(format!("could not install {}: {e}", dest.display()));
    }

    let _ = fs::remove_dir_all(&backup);
    clear_quarantine(dest);
    adhoc_codesign(dest)?;
    Ok(())
}

fn build_bundle_from_source(script: &Path, stage_dir: &Path) -> Result<PathBuf, String> {
    println!(
        "Building {MACOS_SAVER_BUNDLE} from source ({})…",
        script.display()
    );
    let status = Command::new("bash")
        .arg(script)
        .arg("--out")
        .arg(stage_dir)
        .status()
        .map_err(|e| format!("failed to run {}: {e}", script.display()))?;
    if !status.success() {
        return Err("building Redpill.saver from source failed".into());
    }
    let built = stage_dir.join(MACOS_SAVER_BUNDLE);
    validate_bundle_structure(&built)?;
    Ok(built)
}

fn select_saver_release<'a>(
    releases: &'a [Release],
    want: Option<&Version>,
) -> Result<&'a Release, String> {
    if let Some(v) = want {
        return releases
            .iter()
            .find(|r| &r.version == v)
            .ok_or_else(|| format!("no redpill release {v} found"));
    }
    // Prefer the latest non-prerelease that actually includes the macOS screensaver asset.
    if let Some(with_asset) = releases
        .iter()
        .filter(|r| !r.prerelease)
        .filter(|r| {
            r.asset(&macos_saver_asset_name(&r.version.to_string()))
                .is_some()
        })
        .max_by(|a, b| a.version.cmp(&b.version))
    {
        return Ok(with_asset);
    }
    latest_release(&TOOL, releases).map_err(|e| e.to_string())
}

fn download_bundle_from_release(
    want_version: Option<&str>,
    stage_dir: &Path,
) -> Result<(PathBuf, String), String> {
    let want =
        match want_version {
            Some(v) => Some(Version::parse_request(v, TOOL.tag_prefix).ok_or_else(|| {
                format!("invalid version '{v}' (use e.g. 0.5.0 or redpill-v0.5.0)")
            })?),
            None => None,
        };
    let client = ReleaseClient::new(TOOL, &api_base()).map_err(|e| e.to_string())?;
    let releases = client.list().map_err(|e| e.to_string())?;
    let release = select_saver_release(&releases, want.as_ref())?;
    let asset_name = macos_saver_asset_name(&release.version.to_string());
    let asset = release.asset(&asset_name).ok_or_else(|| {
        format!(
            "release {} does not include {asset_name} (use `--from-source` inside a repo checkout)",
            release.tag
        )
    })?;
    let sums_asset = release.require(SUMS_NAME).map_err(|e| e.to_string())?;

    println!("Downloading {asset_name} ({})…", release.tag);
    let archive_bytes = client
        .download(&asset.download_url)
        .map_err(|e| e.to_string())?;
    let sums_bytes = client
        .download(&sums_asset.download_url)
        .map_err(|e| e.to_string())?;
    let sums_text =
        String::from_utf8(sums_bytes).map_err(|_| format!("{SUMS_NAME} is not valid UTF-8"))?;

    println!("Verifying SHA-256…");
    verify_sha256(&archive_bytes, &sums_text, &asset_name).map_err(|e| e.to_string())?;

    let tar_path = stage_dir.join(&asset_name);
    fs::write(&tar_path, &archive_bytes)
        .map_err(|e| format!("could not write temporary archive: {e}"))?;

    let unpack_status = Command::new("/usr/bin/tar")
        .args([
            "-xzf",
            &tar_path.to_string_lossy(),
            "-C",
            &stage_dir.to_string_lossy(),
        ])
        .status()
        .map_err(|e| format!("failed to unpack archive: {e}"))?;
    if !unpack_status.success() {
        return Err(format!("failed to unpack {asset_name}"));
    }

    let bundle = stage_dir.join(MACOS_SAVER_BUNDLE);
    validate_bundle_structure(&bundle)?;
    Ok((bundle, release.version.to_string()))
}

fn install_or_update_macos(req: &ScreensaverRequest) -> Result<(), String> {
    let dest = macos_saver_path().ok_or_else(|| {
        "could not determine home directory for ~/Library/Screen Savers".to_string()
    })?;
    let existing_ver = read_bundle_version(&dest);

    let stage_dir =
        std::env::temp_dir().join(format!("redpill-saver-stage-{}", std::process::id()));
    let _ = fs::remove_dir_all(&stage_dir);
    fs::create_dir_all(&stage_dir)
        .map_err(|e| format!("could not create staging directory: {e}"))?;

    let result = (|| -> Result<(), String> {
        let (staged_bundle, installed_ver) = if req.from_source {
            let script = find_local_build_script().ok_or_else(|| {
                "could not find cli/redpill/saver/build.sh (run from the tools repo or omit --from-source)".to_string()
            })?;
            let bundle = build_bundle_from_source(&script, &stage_dir)?;
            let ver = read_bundle_version(&bundle)
                .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string());
            (bundle, ver)
        } else {
            match download_bundle_from_release(req.version.as_deref(), &stage_dir) {
                Ok(pair) => pair,
                Err(dl_err) => {
                    if let Some(script) = find_local_build_script() {
                        println!(
                            "Release asset unavailable ({dl_err}); building locally from source…"
                        );
                        let bundle = build_bundle_from_source(&script, &stage_dir)?;
                        let ver = read_bundle_version(&bundle)
                            .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string());
                        (bundle, ver)
                    } else {
                        return Err(dl_err);
                    }
                }
            }
        };

        if matches!(req.action, ScreensaverAction::Update)
            && !req.force
            && !req.from_source
            && existing_ver.as_deref() == Some(installed_ver.as_str())
        {
            println!("{MACOS_SAVER_BUNDLE} {installed_ver} is already up to date (pass --force to reinstall)");
            return Ok(());
        }

        install_bundle_atomically(&staged_bundle, &dest)?;
        apply_macos_defaults(req.color.as_deref(), req.font_size, req.speed);
        refresh_macos_screensaver_cache();

        println!(
            "Installed {MACOS_SAVER_BUNDLE} {installed_ver} at {}",
            dest.display()
        );
        println!("Open System Settings → Screen Saver → Other → Redpill (click Options… to pick color & font size).");
        Ok(())
    })();

    let _ = fs::remove_dir_all(&stage_dir);
    result
}

fn fix_macos(req: &ScreensaverRequest) -> Result<(), String> {
    let dest = macos_saver_path().ok_or_else(|| {
        "could not determine home directory for ~/Library/Screen Savers".to_string()
    })?;

    let needs_reinstall = !dest.exists()
        || validate_bundle_structure(&dest).is_err()
        || check_host_arch_slice(&dest).is_err();

    if needs_reinstall {
        println!("Redpill.saver is missing, incomplete, or mismatched — reinstalling…");
        let mut reinstall = req.clone();
        reinstall.action = ScreensaverAction::Install;
        reinstall.force = true;
        return install_or_update_macos(&reinstall);
    }

    let mut repaired = false;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let bin = dest.join("Contents/MacOS/Redpill");
        if let Ok(meta) = fs::metadata(&bin) {
            if (meta.permissions().mode() & 0o111) == 0 {
                fs::set_permissions(&bin, fs::Permissions::from_mode(0o755))
                    .map_err(|e| format!("could not chmod {}: {e}", bin.display()))?;
                println!("Fixed executable permission on {}", bin.display());
                repaired = true;
            }
        }
    }

    if has_quarantine(&dest) {
        clear_quarantine(&dest);
        println!("Removed com.apple.quarantine extended attribute");
        repaired = true;
    }

    if verify_codesign(&dest).is_err() {
        adhoc_codesign(&dest)?;
        println!("Re-signed {MACOS_SAVER_BUNDLE} with ad-hoc signature");
        repaired = true;
    } else {
        println!("Code signature valid");
    }

    apply_macos_defaults(req.color.as_deref(), req.font_size, req.speed);
    refresh_macos_screensaver_cache();
    println!("Refreshed macOS Screen Saver cache (legacyScreenSaver / WallpaperAgent)");

    if repaired {
        println!("Repaired {MACOS_SAVER_BUNDLE} at {}", dest.display());
    } else {
        println!("{MACOS_SAVER_BUNDLE} looks healthy at {}", dest.display());
    }
    Ok(())
}

fn read_macos_default(key: &str) -> Option<String> {
    let out = Command::new("defaults")
        .args(["-currentHost", "read", MACOS_SAVER_DOMAIN, key])
        .output()
        .ok()?;
    if out.status.success() {
        let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if !s.is_empty() {
            return Some(s);
        }
    }
    None
}

fn status_macos() -> Result<(), String> {
    let dest = macos_saver_path().ok_or_else(|| {
        "could not determine home directory for ~/Library/Screen Savers".to_string()
    })?;
    if !dest.exists() {
        println!("Status:     not installed");
        println!("Install:    redpill screensaver install");
        return Ok(());
    }
    let version = read_bundle_version(&dest).unwrap_or_else(|| "unknown".into());
    let sig = match verify_codesign(&dest) {
        Ok(()) => "valid (ad-hoc)".to_string(),
        Err(e) => format!("INVALID ({e}) — run `redpill screensaver fix`"),
    };
    let arch = match check_host_arch_slice(&dest) {
        Ok(info) => info,
        Err(e) => format!("MISMATCH ({e}) — run `redpill screensaver fix`"),
    };
    let quarantine = if has_quarantine(&dest) {
        "PRESENT — run `redpill screensaver fix`"
    } else {
        "none"
    };
    let color = read_macos_default("color").unwrap_or_else(|| "green (default)".into());
    let font_size = match read_macos_default("fontSize") {
        Some(v) => format!("{v}pt"),
        None => format!("{DEFAULT_FONT_SIZE}pt (default)"),
    };
    let speed = read_macos_default("speed").unwrap_or_else(|| format!("{DEFAULT_SPEED} (default)"));

    println!("Path:       {}", dest.display());
    println!("Version:    {version}");
    println!("Signature:  {sig}");
    println!("Quarantine: {quarantine}");
    println!("Binary:     {arch}");
    println!("Settings:   color={color}, fontSize={font_size}, speed={speed}");
    Ok(())
}

fn uninstall_macos() -> Result<(), String> {
    let dest = macos_saver_path().ok_or_else(|| {
        "could not determine home directory for ~/Library/Screen Savers".to_string()
    })?;
    if !dest.exists() {
        println!("{MACOS_SAVER_BUNDLE} is not installed");
        return Ok(());
    }
    fs::remove_dir_all(&dest).map_err(|e| format!("could not remove {}: {e}", dest.display()))?;
    refresh_macos_screensaver_cache();
    println!("Removed {}", dest.display());
    Ok(())
}

fn run_macos(req: ScreensaverRequest) -> Result<(), String> {
    match req.action {
        ScreensaverAction::Install | ScreensaverAction::Update => install_or_update_macos(&req),
        ScreensaverAction::Fix => fix_macos(&req),
        ScreensaverAction::Status => status_macos(),
        ScreensaverAction::Uninstall => uninstall_macos(),
    }
}

// ---------------------------------------------------------------------------
// Linux (Hyprland / Omarchy / Wayland) screensaver management
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinuxSaverConfig {
    pub color: String,
    pub font_size: u8,
    pub speed: u8,
    pub dense: bool,
    pub message: String,
}

impl Default for LinuxSaverConfig {
    fn default() -> Self {
        Self {
            color: "green".into(),
            font_size: DEFAULT_FONT_SIZE,
            speed: DEFAULT_SPEED,
            dense: true,
            message: String::new(),
        }
    }
}

pub fn parse_linux_config(raw: &str) -> LinuxSaverConfig {
    let mut cfg = LinuxSaverConfig::default();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some((k, v)) = trimmed.split_once('=') else {
            continue;
        };
        let key = k.trim();
        let val = v.trim().trim_matches('"').trim_matches('\'');
        match key {
            "COLOR" => {
                if let Ok(c) = validate_saver_color(val) {
                    cfg.color = c;
                }
            }
            "FONT_SIZE" => {
                if let Ok(sz) = validate_font_size(val) {
                    cfg.font_size = sz;
                }
            }
            "SPEED" => {
                if let Ok(sp) = validate_speed(val) {
                    cfg.speed = sp;
                }
            }
            "DENSE" => {
                cfg.dense = !matches!(val.to_ascii_lowercase().as_str(), "0" | "false" | "no");
            }
            "MESSAGE" => {
                cfg.message = val.to_string();
            }
            _ => {}
        }
    }
    cfg
}

pub fn render_linux_config(cfg: &LinuxSaverConfig) -> String {
    let dense = if cfg.dense { 1 } else { 0 };
    let msg = cfg.message.replace('\\', "\\\\").replace('"', "\\\"");
    format!(
        "# redpill OS screensaver settings\n\
         COLOR=\"{}\"\n\
         FONT_SIZE={}\n\
         SPEED={}\n\
         DENSE={dense}\n\
         MESSAGE=\"{msg}\"\n",
        cfg.color, cfg.font_size, cfg.speed
    )
}

pub fn render_linux_launcher_script(version: &str) -> String {
    format!(
        "#!/usr/bin/env bash\n\
         # Managed by redpill screensaver (v{version})\n\
         # Fullscreen idle screensaver launcher for Hyprland / Omarchy / Wayland.\n\
         set -euo pipefail\n\n\
         LOCK_FILE=\"${{XDG_RUNTIME_DIR:-/tmp}}/redpill-screensaver.pid\"\n\
         if [[ -f \"$LOCK_FILE\" ]] && kill -0 \"$(cat \"$LOCK_FILE\" 2>/dev/null)\" 2>/dev/null; then\n\
           exit 0\n\
         fi\n\
         echo \"$$\" > \"$LOCK_FILE\"\n\
         trap 'rm -f \"$LOCK_FILE\"' EXIT\n\n\
         CFG=\"${{XDG_CONFIG_HOME:-$HOME/.config}}/redpill/screensaver.conf\"\n\
         COLOR=\"green\"\n\
         FONT_SIZE={DEFAULT_FONT_SIZE}\n\
         SPEED={DEFAULT_SPEED}\n\
         DENSE=1\n\
         MESSAGE=\"\"\n\
         if [[ -f \"$CFG\" ]]; then\n\
           # shellcheck disable=SC1090\n\
           source \"$CFG\"\n\
         fi\n\n\
         ARGS=(--no-inhibit --exit-on-mouse --speed \"$SPEED\")\n\
         if [[ \"$COLOR\" == \"rainbow\" ]]; then\n\
           ARGS+=(--rainbow)\n\
         else\n\
           ARGS+=(--color \"$COLOR\")\n\
         fi\n\
         if [[ \"$DENSE\" == \"0\" ]]; then\n\
           ARGS+=(--spaced)\n\
         fi\n\
         if [[ -n \"$MESSAGE\" ]]; then\n\
           ARGS+=(-M \"$MESSAGE\")\n\
         fi\n\n\
         REDPILL_BIN=\"$(command -v redpill || echo \"$HOME/.local/bin/redpill\")\"\n\n\
         if command -v ghostty >/dev/null 2>&1; then\n\
           exec ghostty --fullscreen=true --window-decoration=false --background=#000000 \\\n\
             --font-size=\"$FONT_SIZE\" -e \"$REDPILL_BIN\" \"${{ARGS[@]}}\"\n\
         elif command -v alacritty >/dev/null 2>&1; then\n\
           exec alacritty -o window.startup_mode=Fullscreen -o window.decorations=None \\\n\
             -o colors.primary.background='\"#000000\"' -o \"font.size=$FONT_SIZE\" \\\n\
             -e \"$REDPILL_BIN\" \"${{ARGS[@]}}\"\n\
         elif command -v kitty >/dev/null 2>&1; then\n\
           exec kitty --start-as=fullscreen -o background=#000000 -o \"font_size=$FONT_SIZE\" \\\n\
             \"$REDPILL_BIN\" \"${{ARGS[@]}}\"\n\
         elif command -v wezterm >/dev/null 2>&1; then\n\
           exec wezterm start --always-new-process -- \"$REDPILL_BIN\" \"${{ARGS[@]}}\"\n\
         else\n\
           echo \"redpill-screensaver: no supported fullscreen terminal (ghostty, alacritty, kitty, wezterm) found\" >&2\n\
           exit 1\n\
         fi\n"
    )
}

fn detect_linux_terminal() -> Option<&'static str> {
    ["ghostty", "alacritty", "kitty", "wezterm"]
        .into_iter()
        .find(|&term| crate::platform::command_exists(term))
}

fn install_or_update_linux(req: &ScreensaverRequest) -> Result<(), String> {
    let launcher =
        linux_launcher_path().ok_or_else(|| "could not determine ~/.local/bin path".to_string())?;
    let cfg_path = linux_config_path()
        .ok_or_else(|| "could not determine ~/.config/redpill path".to_string())?;

    if let Some(parent) = launcher.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("could not create {}: {e}", parent.display()))?;
    }
    if let Some(parent) = cfg_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("could not create {}: {e}", parent.display()))?;
    }

    let mut cfg = fs::read_to_string(&cfg_path)
        .map(|s| parse_linux_config(&s))
        .unwrap_or_default();
    if let Some(c) = &req.color {
        cfg.color = c.clone();
    }
    if let Some(sz) = req.font_size {
        cfg.font_size = sz;
    }
    if let Some(sp) = req.speed {
        cfg.speed = sp;
    }

    if !cfg_path.exists() || req.color.is_some() || req.font_size.is_some() || req.speed.is_some() {
        fs::write(&cfg_path, render_linux_config(&cfg))
            .map_err(|e| format!("could not write {}: {e}", cfg_path.display()))?;
    }

    let script = render_linux_launcher_script(env!("CARGO_PKG_VERSION"));
    fs::write(&launcher, script)
        .map_err(|e| format!("could not write {}: {e}", launcher.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&launcher, fs::Permissions::from_mode(0o755))
            .map_err(|e| format!("could not chmod {}: {e}", launcher.display()))?;
    }

    println!(
        "Installed Linux screensaver launcher at {}",
        launcher.display()
    );
    println!("Config: {}", cfg_path.display());
    println!("\nAdd to ~/.config/hypr/hypridle.conf:");
    println!("  listener {{");
    println!("    timeout = 180");
    println!("    on-timeout = {}", launcher.display());
    println!("  }}");
    Ok(())
}

fn fix_linux(req: &ScreensaverRequest) -> Result<(), String> {
    if detect_linux_terminal().is_none() {
        return Err(
            "no supported fullscreen terminal found (install ghostty, alacritty, kitty, or wezterm)"
                .into(),
        );
    }
    install_or_update_linux(req)?;
    println!("Repaired Linux screensaver launcher and verified terminal backend");
    Ok(())
}

fn status_linux() -> Result<(), String> {
    let launcher =
        linux_launcher_path().ok_or_else(|| "could not determine ~/.local/bin path".to_string())?;
    let cfg_path = linux_config_path()
        .ok_or_else(|| "could not determine ~/.config/redpill path".to_string())?;
    if !launcher.exists() {
        println!("Status:   not installed");
        println!("Install:  redpill screensaver install");
        return Ok(());
    }
    let cfg = fs::read_to_string(&cfg_path)
        .map(|s| parse_linux_config(&s))
        .unwrap_or_default();
    let term = detect_linux_terminal().unwrap_or("none found — install ghostty/alacritty/kitty");
    println!("Launcher: {}", launcher.display());
    println!("Config:   {}", cfg_path.display());
    println!("Terminal: {term}");
    println!(
        "Settings: color={}, fontSize={}pt, speed={}, dense={}",
        cfg.color, cfg.font_size, cfg.speed, cfg.dense
    );
    Ok(())
}

fn uninstall_linux() -> Result<(), String> {
    let launcher =
        linux_launcher_path().ok_or_else(|| "could not determine ~/.local/bin path".to_string())?;
    if !launcher.exists() {
        println!("redpill-screensaver is not installed");
        return Ok(());
    }
    fs::remove_file(&launcher)
        .map_err(|e| format!("could not remove {}: {e}", launcher.display()))?;
    println!("Removed {}", launcher.display());
    Ok(())
}

fn run_linux(req: ScreensaverRequest) -> Result<(), String> {
    match req.action {
        ScreensaverAction::Install | ScreensaverAction::Update => install_or_update_linux(&req),
        ScreensaverAction::Fix => fix_linux(&req),
        ScreensaverAction::Status => status_linux(),
        ScreensaverAction::Uninstall => uninstall_linux(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn parses_screensaver_subcommands_and_flags() {
        let ScreensaverCommand::Run(req) = parse_screensaver(&args(&[
            "redpill",
            "screensaver",
            "install",
            "--from-source",
            "--color",
            "cyan",
            "--font-size",
            "24",
            "--speed",
            "8",
        ]))
        .unwrap()
        .unwrap() else {
            panic!("expected install request");
        };
        assert_eq!(req.action, ScreensaverAction::Install);
        assert!(req.from_source);
        assert_eq!(req.color.as_deref(), Some("cyan"));
        assert_eq!(req.font_size, Some(24));
        assert_eq!(req.speed, Some(8));

        let ScreensaverCommand::Run(fix_req) =
            parse_screensaver(&args(&["redpill", "screensaver", "repair"]))
                .unwrap()
                .unwrap()
        else {
            panic!("expected fix request");
        };
        assert_eq!(fix_req.action, ScreensaverAction::Fix);

        assert_eq!(
            parse_screensaver(&args(&["redpill", "screensaver", "--help"])),
            Some(Ok(ScreensaverCommand::Help))
        );
        assert!(parse_screensaver(&args(&[
            "redpill",
            "screensaver",
            "install",
            "--color",
            "neon"
        ]))
        .unwrap()
        .is_err());
        assert!(parse_screensaver(&args(&[
            "redpill",
            "screensaver",
            "install",
            "--font-size",
            "8"
        ]))
        .unwrap()
        .is_err());
        assert!(parse_screensaver(&args(&["redpill", "--help"])).is_none());
    }

    #[test]
    fn parses_plist_short_version_and_linux_config_roundtrip() {
        let plist = r#"
        <dict>
            <key>CFBundleName</key>
            <string>Redpill</string>
            <key>CFBundleShortVersionString</key>
            <string>0.5.0</string>
        </dict>
        "#;
        assert_eq!(parse_plist_short_version(plist).as_deref(), Some("0.5.0"));

        let cfg = LinuxSaverConfig {
            color: "magenta".into(),
            font_size: 24,
            speed: 8,
            dense: false,
            message: "Wake up, Neo".into(),
        };
        let rendered = render_linux_config(&cfg);
        assert_eq!(parse_linux_config(&rendered), cfg);
    }

    #[test]
    fn linux_launcher_uses_no_inhibit_exit_on_mouse_and_default_large_font() {
        let script = render_linux_launcher_script("0.5.0");
        assert!(script.contains("--no-inhibit"));
        assert!(script.contains("--exit-on-mouse"));
        assert!(script.contains(&format!("FONT_SIZE={DEFAULT_FONT_SIZE}")));
        assert!(script.contains("ghostty"));
        assert!(script.contains("alacritty"));
    }
}
