use std::process::Command;

fn redpill_bin() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_redpill"));
    cmd.env("REDPILL_NO_UPDATE_CHECK", "1");
    cmd
}

#[test]
fn doctor_help_and_unknown_option() {
    let help = redpill_bin().args(["doctor", "--help"]).output().unwrap();
    assert!(help.status.success());
    let stdout = String::from_utf8_lossy(&help.stdout);
    assert!(stdout.contains("usage: redpill doctor"), "{stdout}");
    assert!(stdout.contains("--json"), "{stdout}");

    let bad = redpill_bin().args(["doctor", "--nope"]).output().unwrap();
    assert_eq!(bad.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&bad.stderr).contains("unknown doctor option"));
}

#[test]
fn doctor_human_and_json_output_cover_all_sections() {
    let human = redpill_bin().arg("doctor").output().unwrap();
    let stdout = String::from_utf8_lossy(&human.stdout);
    assert!(
        stdout.contains("Terminal & Theme")
            && stdout.contains("Sleep Inhibition")
            && stdout.contains("Display Control")
            && stdout.contains("Screen Lock & Focus Tracking")
            && stdout.contains("Font Resizing")
            && stdout.contains("Self-Update & Installation")
            && stdout.contains("Summary:"),
        "unexpected doctor output:\n{stdout}"
    );

    let json_out = redpill_bin().args(["doctor", "--json"]).output().unwrap();
    let json_str = String::from_utf8_lossy(&json_out.stdout);
    let parsed: serde_json::Value = serde_json::from_str(&json_str).expect("valid JSON");
    assert_eq!(parsed["sections"].as_array().unwrap().len(), 6);
    assert!(parsed["summary"]["ok"].is_u64());
    assert!(parsed["summary"]["warn"].is_u64());
    assert!(parsed["summary"]["error"].is_u64());
}

#[test]
fn doctor_reports_error_when_no_sleep_inhibitor_is_on_path() {
    // Clearing PATH removes caffeinate (macOS) and PATH inhibitors (Linux),
    // except /usr/bin/systemd-inhibit which is checked by absolute path on Linux.
    if cfg!(target_os = "macos") {
        let out = redpill_bin()
            .args(["doctor", "--json"])
            .env("PATH", "")
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1));
        let parsed: serde_json::Value = serde_json::from_slice(&out.stdout).expect("valid JSON");
        assert!(parsed["summary"]["error"].as_u64().unwrap() >= 1);
    }
}

#[test]
fn separator_does_not_dispatch_doctor_subcommand() {
    let out = redpill_bin()
        .args(["--", "echo", "doctor"])
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "doctor");
}
