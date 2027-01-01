use std::io::Write;
use std::process::{Command, Stdio};

fn redpill_bin() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_redpill"));
    cmd.env("REDPILL_NO_UPDATE_CHECK", "1");
    cmd
}

#[test]
fn interactive_confirm_and_cancel_prompts_pass_through() {
    let script = r#"printf 'Proceed? [Y/n] '; read ans; case "$ans" in y|Y) echo CONFIRMED; exit 0;; *) echo CANCELLED; exit 3;; esac"#;

    // Confirm with "y"
    let mut child = redpill_bin()
        .args(["sh", "-c", script])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"y\n").unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("Proceed? [Y/n]"), "{stdout}");
    assert!(stdout.contains("CONFIRMED"), "{stdout}");

    // Cancel with "n" and preserve non-zero exit code 3
    let mut child = redpill_bin()
        .args(["sh", "-c", script])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"n\n").unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(3));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("CANCELLED"), "{stdout}");
}

#[test]
fn child_flags_like_dash_y_and_help_are_not_consumed_by_redpill() {
    let out = redpill_bin()
        .args([
            "sh",
            "-c",
            r#"printf '%s|%s\n' "$1" "$2""#,
            "_",
            "-y",
            "--help",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "-y|--help");
}

#[test]
fn missing_command_returns_127() {
    let out = redpill_bin()
        .args(["redpill-definitely-missing-cmd-98765", "-y"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(127));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("command not found"), "{stderr}");
}

#[test]
fn explicit_separator_runs_commands_named_update() {
    let out = redpill_bin()
        .args(["--", "echo", "update", "--check"])
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "update --check"
    );
}

#[cfg(unix)]
#[test]
fn sighup_forwarded_as_sighup_not_sigterm() {
    use std::io::{BufRead, BufReader};
    use std::time::Duration;

    let script = r#"trap 'echo GOT_HUP; exit 29' HUP; trap 'echo GOT_TERM; exit 43' TERM; echo READY; while true; do sleep 0.1; done"#;
    let mut child = redpill_bin()
        .args(["sh", "-c", script])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    let mut reader = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    assert_eq!(line.trim(), "READY");

    // Send SIGHUP directly to redpill and verify the child receives HUP (not TERM).
    unsafe {
        libc::kill(child.id() as libc::pid_t, libc::SIGHUP);
    }

    let status = child.wait().unwrap();
    let mut rest = String::new();
    let _ = std::io::Read::read_to_string(&mut reader, &mut rest);
    // Give child output flush a brief guarantee via wait() already completed.
    let _ = Duration::from_millis(0);
    assert_eq!(status.code(), Some(29), "stdout: {rest:?}");
    assert!(rest.contains("GOT_HUP"), "stdout: {rest:?}");
}
