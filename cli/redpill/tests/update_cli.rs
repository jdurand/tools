use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::os::unix::fs::symlink;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::thread;

fn pack(name: &str, body: &[u8]) -> Vec<u8> {
    let mut tar_buf = Vec::new();
    {
        let mut builder = tar::Builder::new(&mut tar_buf);
        let mut header = tar::Header::new_gnu();
        header.set_path(name).unwrap();
        header.set_size(body.len() as u64);
        header.set_mode(0o755);
        header.set_cksum();
        builder.append(&header, body).unwrap();
        builder.finish().unwrap();
    }
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(&tar_buf).unwrap();
    encoder.finish().unwrap()
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn host_triple() -> &'static str {
    if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        "x86_64-unknown-linux-gnu"
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        "aarch64-unknown-linux-gnu"
    } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        "aarch64-apple-darwin"
    } else {
        "x86_64-apple-darwin"
    }
}

fn start_fake(version: &str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let base = format!("http://{addr}");
    let triple = host_triple();
    let archive_name = format!("redpill-v{version}-{triple}.tar.gz");
    let archive = pack("redpill", b"fake-redpill-release-bin");
    let sums = format!("{}  {archive_name}\n", sha256_hex(&archive));
    let mut files = HashMap::new();
    files.insert(format!("/download/{archive_name}"), archive);
    files.insert("/download/SHA256SUMS".into(), sums.into_bytes());
    let json = format!(
        r#"[{{"tag_name":"redpill-v{version}","draft":false,"prerelease":false,"body":"notes","assets":[{{"name":"{archive_name}","browser_download_url":"{base}/download/{archive_name}"}},{{"name":"SHA256SUMS","browser_download_url":"{base}/download/SHA256SUMS"}}]}}]"#
    );
    let files = Arc::new(Mutex::new(files));
    let json = Arc::new(json);
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let path = req
                .lines()
                .next()
                .and_then(|l| l.split_whitespace().nth(1))
                .unwrap_or("/");
            let (status, body) = if path.starts_with("/repos/") {
                (200, json.as_bytes().to_vec())
            } else if let Some(bytes) = files.lock().unwrap().get(path).cloned() {
                (200, bytes)
            } else {
                (404, b"missing".to_vec())
            };
            let header = format!(
                "HTTP/1.1 {status} OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(header.as_bytes());
            let _ = stream.write_all(&body);
        }
    });
    base
}

fn redpill_bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_redpill"))
}

#[test]
fn help_and_version_work_for_primary_and_aliases() {
    let out = redpill_bin().arg("--version").output().unwrap();
    assert!(out.status.success());
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.contains("redpill") && text.contains(env!("CARGO_PKG_VERSION")),
        "{text}"
    );

    let help = redpill_bin().arg("--help").output().unwrap();
    assert!(help.status.success());
    let help_text = String::from_utf8_lossy(&help.stdout);
    assert!(help_text.contains("USAGE:"), "{help_text}");
    assert!(help_text.contains("--blank"), "{help_text}");

    // Symlink invocation as matrix-nap and powernap adapts help output.
    let tmp = tempfile::tempdir().unwrap();
    let matrix_link = tmp.path().join("matrix-nap");
    let power_link = tmp.path().join("powernap");
    symlink(env!("CARGO_BIN_EXE_redpill"), &matrix_link).unwrap();
    symlink(env!("CARGO_BIN_EXE_redpill"), &power_link).unwrap();

    let m_help = Command::new(&matrix_link).arg("--help").output().unwrap();
    assert!(m_help.status.success());
    assert!(String::from_utf8_lossy(&m_help.stdout).contains("matrix-nap —"));

    let p_help = Command::new(&power_link).arg("--help").output().unwrap();
    assert!(p_help.status.success());
    assert!(String::from_utf8_lossy(&p_help.stdout).contains("powernap —"));
}

#[test]
fn update_help_prints_to_stdout_and_succeeds() {
    let out = redpill_bin().args(["update", "--help"]).output().unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stderr}");
    assert!(stdout.contains("usage:"), "{stdout}");
    assert!(stdout.contains("redpill release"), "{stdout}");
    assert!(stderr.is_empty(), "{stderr}");
}

#[test]
fn leading_options_do_not_dispatch_update() {
    let help = redpill_bin().args(["--help", "update"]).output().unwrap();
    let stdout = String::from_utf8_lossy(&help.stdout);
    assert!(help.status.success());
    assert!(!stdout.contains("Download and install a redpill release"));
}

#[test]
fn update_check_reads_fake_release_and_writes_cache() {
    let api = start_fake("9.9.9");
    let cache_dir = tempfile::tempdir().unwrap();
    let out = redpill_bin()
        .args(["update", "--check"])
        .env("REDPILL_GITHUB_API", &api)
        .env("REDPILL_CACHE_DIR", cache_dir.path())
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "stderr: {stderr}\nstdout: {stdout}");
    assert!(stdout.contains("9.9.9"), "{stdout}");
    assert!(cache_dir.path().join("update-check.json").exists());
}
