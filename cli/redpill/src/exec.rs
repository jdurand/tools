//! Run an arbitrary (including interactive) command while keeping the device awake.
//!
//! Inherits stdin/stdout/stderr directly so interactive prompts (`Y/n`,
//! passwords, spinners, TTY colors, `Ctrl+C`) behave identically to running the
//! command directly in the shell, while holding the platform sleep inhibitor
//! for the lifetime of the child process.

use crate::inhibitor::{InhibitMode, InhibitorGuard};
use std::io;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExecOutcome {
    pub exit_code: i32,
    /// `true` only when the child command was successfully spawned and exited
    /// normally (not killed by a signal, and not a spawn/wait failure).
    pub completed_normally: bool,
}

/// Run `cmd[0]` with `cmd[1..]` while keeping the system awake.
///
/// Signal handling:
/// - `SIGINT` (`Ctrl+C`) is caught/ignored by `redpill` so the foreground child
///   handles `Ctrl+C` naturally (confirm/cancel prompts, graceful cleanup) and
///   `redpill` still reaps it, releases the sleep inhibitor, and returns its
///   exact exit status.
/// - `SIGTERM` and `SIGHUP` sent directly to `redpill` are tracked separately
///   and forwarded as the same signal to the child so it can run its matching
///   handler before the inhibitor is released.
pub fn run_exec(
    cmd: &[String],
    mode: InhibitMode,
    reason: &str,
    invoked_name: &str,
) -> ExecOutcome {
    let Some((program, args)) = cmd.split_first() else {
        eprintln!("{invoked_name}: missing command");
        return ExecOutcome {
            exit_code: 2,
            completed_normally: false,
        };
    };

    let mut inhibitor = InhibitorGuard::start(mode, None, reason);

    // Register signal handlers before spawning so Ctrl+C during interactive
    // child prompts does not abruptly kill redpill before the child finishes.
    let int_received = Arc::new(AtomicBool::new(false));
    let term_received = Arc::new(AtomicBool::new(false));
    let hup_received = Arc::new(AtomicBool::new(false));
    #[cfg(unix)]
    let signal_ids = {
        let mut ids = Vec::new();
        for (sig, flag) in [
            (signal_hook::consts::SIGINT, Arc::clone(&int_received)),
            (signal_hook::consts::SIGTERM, Arc::clone(&term_received)),
            (signal_hook::consts::SIGHUP, Arc::clone(&hup_received)),
        ] {
            if let Ok(id) = signal_hook::flag::register(sig, flag) {
                ids.push(id);
            }
        }
        ids
    };

    let mut child = match Command::new(program)
        .args(args)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .spawn()
    {
        Ok(child) => child,
        Err(err) => {
            #[cfg(unix)]
            for id in signal_ids {
                signal_hook::low_level::unregister(id);
            }
            inhibitor.stop();
            let code = match err.kind() {
                io::ErrorKind::NotFound => {
                    eprintln!("{invoked_name}: command not found: {program}");
                    127
                }
                io::ErrorKind::PermissionDenied => {
                    eprintln!("{invoked_name}: permission denied: {program}");
                    126
                }
                _ => {
                    eprintln!("{invoked_name}: failed to run '{program}': {err}");
                    1
                }
            };
            return ExecOutcome {
                exit_code: code,
                completed_normally: false,
            };
        }
    };

    let mut forwarded_term = false;
    let mut forwarded_hup = false;
    let status = loop {
        if !forwarded_term && term_received.load(Ordering::Relaxed) {
            forwarded_term = true;
            #[cfg(unix)]
            {
                // SAFETY: sending SIGTERM to our own still-running child PID.
                unsafe {
                    libc::kill(child.id() as libc::pid_t, libc::SIGTERM);
                }
            }
        }
        if !forwarded_hup && hup_received.load(Ordering::Relaxed) {
            forwarded_hup = true;
            #[cfg(unix)]
            {
                // SAFETY: sending SIGHUP to our own still-running child PID.
                unsafe {
                    libc::kill(child.id() as libc::pid_t, libc::SIGHUP);
                }
            }
        }

        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) => thread::sleep(Duration::from_millis(25)),
            Err(err) => break Err(err),
        }
    };

    #[cfg(unix)]
    for id in signal_ids {
        signal_hook::low_level::unregister(id);
    }
    inhibitor.stop();

    match status {
        Ok(status) => {
            if let Some(code) = status.code() {
                ExecOutcome {
                    exit_code: code,
                    completed_normally: true,
                }
            } else {
                #[cfg(unix)]
                {
                    use std::os::unix::process::ExitStatusExt;
                    let sig = status.signal().unwrap_or(1);
                    ExecOutcome {
                        exit_code: 128 + sig,
                        completed_normally: false,
                    }
                }
                #[cfg(not(unix))]
                {
                    ExecOutcome {
                        exit_code: 1,
                        completed_normally: false,
                    }
                }
            }
        }
        Err(err) => {
            eprintln!("{invoked_name}: failed waiting for '{program}': {err}");
            ExecOutcome {
                exit_code: 1,
                completed_normally: false,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn propagates_exit_codes_and_distinguishes_spawn_failure() {
        let ok = run_exec(
            &["sh".into(), "-c".into(), "exit 0".into()],
            InhibitMode::SystemOnly,
            "redpill-test",
            "redpill",
        );
        assert_eq!(ok.exit_code, 0);
        assert!(ok.completed_normally);

        let fail = run_exec(
            &["sh".into(), "-c".into(), "exit 42".into()],
            InhibitMode::SystemOnly,
            "redpill-test",
            "redpill",
        );
        assert_eq!(fail.exit_code, 42);
        assert!(fail.completed_normally);

        let missing = run_exec(
            &["redpill-definitely-nonexistent-binary-12345".into()],
            InhibitMode::SystemOnly,
            "redpill-test",
            "redpill",
        );
        assert_eq!(missing.exit_code, 127);
        assert!(!missing.completed_normally);
    }
}
