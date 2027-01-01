//! Display-off keep-awake mode (`redpill --blank` / `powernap`).
//!
//! Uses the platform `DisplayChain` and `InhibitorGuard` adapters to turn off
//! displays while keeping the system awake until displays wake, duration
//! expires, or Ctrl+C.

use crate::inhibitor::{InhibitMode, InhibitorGuard};
use crate::platform::{display_controller_chain, DisplayChain};
use anyhow::{bail, Result};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

struct WakeGuard<'a> {
    displays: &'a DisplayChain,
    active: bool,
}

impl<'a> WakeGuard<'a> {
    fn new(displays: &'a DisplayChain) -> Self {
        Self {
            displays,
            active: true,
        }
    }
}

impl Drop for WakeGuard<'_> {
    fn drop(&mut self) {
        if self.active {
            self.displays.wake_displays();
            self.active = false;
        }
    }
}

fn sleep_interruptible(total: Duration, stop: &AtomicBool) -> bool {
    let start = Instant::now();
    while start.elapsed() < total {
        if stop.load(Ordering::Relaxed) {
            return false;
        }
        let remaining = total.saturating_sub(start.elapsed());
        thread::sleep(remaining.min(Duration::from_millis(50)));
    }
    !stop.load(Ordering::Relaxed)
}

pub fn run_powernap(duration: Option<Duration>, reason: &str, stop: Arc<AtomicBool>) -> Result<()> {
    let displays = display_controller_chain();
    let inhibitor = InhibitorGuard::start(InhibitMode::SystemOnly, duration, reason);
    run_powernap_with(
        duration,
        stop,
        inhibitor,
        &displays,
        Duration::from_millis(300),
    )
}

pub fn run_powernap_with(
    duration: Option<Duration>,
    stop: Arc<AtomicBool>,
    mut inhibitor: InhibitorGuard,
    displays: &DisplayChain,
    launch_delay: Duration,
) -> Result<()> {
    if inhibitor.active_adapters().is_empty() {
        bail!("could not start any sleep inhibitor; refusing to turn off displays");
    }

    // Brief pause so the Enter key release from launching doesn't immediately
    // wake the display (e.g. via Hyprland key_press_enables_dpms).
    if !sleep_interruptible(launch_delay, &stop) {
        return Ok(());
    }

    let _wake_guard = WakeGuard::new(displays);
    displays.sleep_displays()?;

    // Wait up to ~2s for the display to report asleep.
    let mut saw_asleep = false;
    for _ in 0..10 {
        if stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        if displays.is_asleep() == Some(true) {
            saw_asleep = true;
            break;
        }
        if !sleep_interruptible(Duration::from_millis(200), &stop) {
            return Ok(());
        }
    }

    let start = Instant::now();
    loop {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        if let Some(dur) = duration {
            if start.elapsed() >= dur {
                break;
            }
        }
        if !inhibitor.is_alive() {
            break;
        }
        // Keep polling even if the initial 2s window missed the transition, and
        // treat `None` (transient query error) as unknown rather than awake.
        match displays.is_asleep() {
            Some(true) => saw_asleep = true,
            Some(false) if saw_asleep => break,
            Some(false) | None => {}
        }
        if !sleep_interruptible(Duration::from_millis(250), &stop) {
            break;
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::{DisplayController, SleepInhibitor};
    use std::sync::atomic::AtomicUsize;

    struct FakeInhibitor;
    impl SleepInhibitor for FakeInhibitor {
        fn name(&self) -> &'static str {
            "fake"
        }
        fn start(&mut self, _: InhibitMode, _: Option<Duration>, _: &str) -> bool {
            true
        }
        fn stop(&mut self) {}
    }

    struct SequenceDisplay {
        states: Vec<Option<bool>>,
        idx: AtomicUsize,
        woke: Arc<AtomicBool>,
    }

    impl DisplayController for SequenceDisplay {
        fn name(&self) -> &'static str {
            "seq-display"
        }
        fn is_available(&self) -> bool {
            true
        }
        fn sleep_displays(&self) -> Result<()> {
            Ok(())
        }
        fn wake_displays(&self) -> bool {
            self.woke.store(true, Ordering::SeqCst);
            true
        }
        fn is_asleep(&self) -> Option<bool> {
            let n = self.idx.fetch_add(1, Ordering::SeqCst);
            self.states.get(n).copied().unwrap_or(Some(false))
        }
    }

    #[test]
    fn powernap_ignores_transient_unknown_and_exits_on_wake() {
        let stop = Arc::new(AtomicBool::new(false));
        let inhibitor = InhibitorGuard::start_with_adapters(
            vec![Box::new(FakeInhibitor)],
            InhibitMode::SystemOnly,
            None,
            "test",
        );
        let woke = Arc::new(AtomicBool::new(false));
        // Asleep -> transient None (must NOT wake) -> still asleep -> awake!
        let chain = DisplayChain::new(vec![Box::new(SequenceDisplay {
            states: vec![Some(true), None, Some(true), Some(false)],
            idx: AtomicUsize::new(0),
            woke: Arc::clone(&woke),
        })]);

        run_powernap_with(None, stop, inhibitor, &chain, Duration::ZERO).unwrap();
        assert!(woke.load(Ordering::SeqCst));
    }

    #[test]
    fn powernap_rejects_empty_inhibitor() {
        let stop = Arc::new(AtomicBool::new(false));
        let inhibitor =
            InhibitorGuard::start_with_adapters(vec![], InhibitMode::SystemOnly, None, "test");
        let woke = Arc::new(AtomicBool::new(false));
        let chain = DisplayChain::new(vec![Box::new(SequenceDisplay {
            states: vec![Some(true)],
            idx: AtomicUsize::new(0),
            woke: Arc::clone(&woke),
        })]);

        let err = run_powernap_with(None, stop, inhibitor, &chain, Duration::ZERO);
        assert!(err.is_err());
        assert!(!woke.load(Ordering::SeqCst));
    }
}
