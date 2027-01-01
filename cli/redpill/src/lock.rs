//! Screen locking and OS-level window focus monitoring built on platform adapters.

use crate::platform::{
    focus_tracker_adapters, lock_with_adapters, screen_locker_adapters, select_focus_tracker,
    FocusTracker,
};
use anyhow::{bail, Result};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

/// Lock the screen immediately using the first available platform locker.
pub fn trigger_lock() -> Result<()> {
    let lockers = screen_locker_adapters();
    if !lock_with_adapters(&lockers) {
        bail!("lock requested but no locker succeeded");
    }
    Ok(())
}

/// Polls the OS frontmost window via the platform `FocusTracker` adapter and
/// sets `focus_lost` when focus moves away from the terminal that launched us.
pub struct FocusMonitor {
    stop: Arc<AtomicBool>,
    focus_lost: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl FocusMonitor {
    pub fn start() -> Self {
        match select_focus_tracker(focus_tracker_adapters()) {
            Some(tracker) => Self::start_with_tracker(tracker, Duration::from_millis(500)),
            None => Self {
                stop: Arc::new(AtomicBool::new(false)),
                focus_lost: Arc::new(AtomicBool::new(false)),
                handle: None,
            },
        }
    }

    pub fn start_with_tracker(tracker: Box<dyn FocusTracker>, poll_interval: Duration) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let focus_lost = Arc::new(AtomicBool::new(false));

        let Some(initial_app) = tracker.active_window_id() else {
            return Self {
                stop,
                focus_lost,
                handle: None,
            };
        };

        let stop_bg = Arc::clone(&stop);
        let lost_bg = Arc::clone(&focus_lost);

        let handle = thread::spawn(move || {
            let slice = Duration::from_millis(50);
            while !stop_bg.load(Ordering::Relaxed) {
                let mut waited = Duration::ZERO;
                while waited < poll_interval {
                    if stop_bg.load(Ordering::Relaxed) {
                        return;
                    }
                    let step = (poll_interval - waited).min(slice);
                    thread::sleep(step);
                    waited += step;
                }
                if let Some(current) = tracker.active_window_id() {
                    if current != initial_app {
                        lost_bg.store(true, Ordering::SeqCst);
                        return;
                    }
                }
            }
        });

        Self {
            stop,
            focus_lost,
            handle: Some(handle),
        }
    }

    pub fn focus_lost(&self) -> bool {
        self.focus_lost.load(Ordering::SeqCst)
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for FocusMonitor {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    struct FakeTracker {
        calls: AtomicUsize,
    }

    impl FocusTracker for FakeTracker {
        fn name(&self) -> &'static str {
            "fake"
        }
        fn is_available(&self) -> bool {
            true
        }
        fn active_window_id(&self) -> Option<String> {
            let n = self.calls.fetch_add(1, Ordering::SeqCst);
            if n == 0 {
                Some("ghostty".into())
            } else {
                Some("firefox".into())
            }
        }
    }

    #[test]
    fn focus_monitor_detects_window_change() {
        let mut mon = FocusMonitor::start_with_tracker(
            Box::new(FakeTracker {
                calls: AtomicUsize::new(0),
            }),
            Duration::from_millis(10),
        );
        for _ in 0..50 {
            if mon.focus_lost() {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(mon.focus_lost());
        mon.stop();
    }
}
