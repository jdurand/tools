//! Modular platform adapter traits and runtime detection for macOS, Linux,
//! Hyprland, Omarchy, and Ghostty.

pub mod ghostty;
pub mod hyprland;
pub mod linux;
pub mod macos;
pub mod omarchy;
pub mod rex;

use crate::font_size::FontSizeSpec;
use anyhow::{bail, Result};
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InhibitMode {
    /// Prevent display, idle, disk, and system sleep (screensaver mode).
    DisplayAndSystem,
    /// Prevent idle and system sleep, but allow displays to sleep (powernap mode).
    SystemOnly,
}

/// Adapter for preventing system or display idle/sleep.
pub trait SleepInhibitor: Send {
    fn name(&self) -> &'static str;
    fn is_available(&self) -> bool {
        true
    }
    fn start(&mut self, mode: InhibitMode, duration: Option<Duration>, reason: &str) -> bool;
    fn is_alive(&mut self) -> bool {
        true
    }
    fn stop(&mut self);
}

/// Adapter for turning displays off/on and querying whether they are asleep.
pub trait DisplayController: Send + Sync {
    fn name(&self) -> &'static str;
    fn is_available(&self) -> bool;
    fn sleep_displays(&self) -> Result<()>;
    fn wake_displays(&self) -> bool;
    fn is_asleep(&self) -> Option<bool> {
        None
    }
}

/// Adapter for locking the user's session/screen.
pub trait ScreenLocker: Send + Sync {
    fn name(&self) -> &'static str;
    fn is_available(&self) -> bool;
    fn lock(&self) -> bool;
}

/// Adapter for identifying the currently focused OS window or application.
pub trait FocusTracker: Send + Sync {
    fn name(&self) -> &'static str;
    fn is_available(&self) -> bool;
    fn active_window_id(&self) -> Option<String>;
}

/// Adapter for temporarily resizing and restoring the terminal font size.
pub trait FontController: Send {
    fn name(&self) -> &'static str;
    fn is_available(&self) -> bool;
    /// Whether `reset()` addresses the originating terminal by identity and is
    /// safe to call after focus has moved to another window.
    fn supports_unfocused_reset(&self) -> bool {
        false
    }
    fn apply(&mut self, spec: FontSizeSpec) -> bool;
    fn reset(&mut self);
}

/// Runs multiple sleep inhibitors together (e.g. systemd-inhibit + Omarchy +
/// Hyprland on Linux) and stops all active ones in reverse order on drop.
pub struct CompositeInhibitor {
    active: Vec<Box<dyn SleepInhibitor>>,
    stopped: bool,
}

impl CompositeInhibitor {
    pub fn start_all(
        adapters: Vec<Box<dyn SleepInhibitor>>,
        mode: InhibitMode,
        duration: Option<Duration>,
        reason: &str,
    ) -> Self {
        let mut active = Vec::new();
        for mut adapter in adapters {
            if adapter.start(mode, duration, reason) {
                active.push(adapter);
            }
        }
        Self {
            active,
            stopped: false,
        }
    }

    pub fn active_names(&self) -> Vec<&'static str> {
        self.active.iter().map(|a| a.name()).collect()
    }

    /// Returns `true` if all active inhibitors are still alive.
    pub fn is_alive(&mut self) -> bool {
        self.active.iter_mut().all(|a| a.is_alive())
    }

    pub fn stop(&mut self) {
        if self.stopped {
            return;
        }
        self.stopped = true;
        for adapter in self.active.iter_mut().rev() {
            adapter.stop();
        }
        self.active.clear();
    }
}

impl Drop for CompositeInhibitor {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Coordinates display sleep/wake and sleep-state queries across a prioritized
/// chain of platform display adapters (e.g. Omarchy + Hyprland on Linux).
pub struct DisplayChain {
    adapters: Vec<Box<dyn DisplayController>>,
    last_slept: Mutex<Option<usize>>,
}

impl DisplayChain {
    pub fn new(adapters: Vec<Box<dyn DisplayController>>) -> Self {
        Self {
            adapters,
            last_slept: Mutex::new(None),
        }
    }

    pub fn sleep_displays(&self) -> Result<()> {
        for (idx, adapter) in self.adapters.iter().enumerate() {
            if adapter.is_available() && adapter.sleep_displays().is_ok() {
                if let Ok(mut guard) = self.last_slept.lock() {
                    *guard = Some(idx);
                }
                return Ok(());
            }
        }
        bail!("no supported display sleep backend found")
    }

    pub fn wake_displays(&self) {
        let preferred = self.last_slept.lock().ok().and_then(|mut g| g.take());
        if let Some(idx) = preferred {
            if let Some(adapter) = self.adapters.get(idx) {
                if adapter.is_available() && adapter.wake_displays() {
                    return;
                }
            }
        }
        for (idx, adapter) in self.adapters.iter().enumerate() {
            if Some(idx) == preferred {
                continue;
            }
            if adapter.is_available() && adapter.wake_displays() {
                return;
            }
        }
    }

    /// Returns `Some(true)` if asleep, `Some(false)` if awake, or `None` if no
    /// adapter could determine the current display state.
    pub fn is_asleep(&self) -> Option<bool> {
        for adapter in &self.adapters {
            if adapter.is_available() {
                if let Some(asleep) = adapter.is_asleep() {
                    return Some(asleep);
                }
            }
        }
        None
    }

    /// Names of all adapters in this chain paired with their availability.
    pub fn adapter_statuses(&self) -> Vec<(&'static str, bool)> {
        self.adapters
            .iter()
            .map(|a| (a.name(), a.is_available()))
            .collect()
    }
}

/// Selects the first available `ScreenLocker` adapter and invokes it.
pub fn lock_with_adapters(adapters: &[Box<dyn ScreenLocker>]) -> bool {
    for adapter in adapters {
        if adapter.is_available() && adapter.lock() {
            return true;
        }
    }
    false
}

/// Selects the first available `FocusTracker` adapter.
pub fn select_focus_tracker(adapters: Vec<Box<dyn FocusTracker>>) -> Option<Box<dyn FocusTracker>> {
    adapters.into_iter().find(|a| a.is_available())
}

/// Build the platform's sleep inhibitor adapter stack.
pub fn sleep_inhibitor_adapters() -> Vec<Box<dyn SleepInhibitor>> {
    if cfg!(target_os = "macos") {
        vec![Box::new(macos::CaffeinateInhibitor::new())]
    } else {
        vec![
            Box::new(linux::SystemdInhibitor::new()),
            Box::new(omarchy::OmarchyInhibitor::new()),
            Box::new(hyprland::HyprlandInhibitor::new()),
        ]
    }
}

/// Build the platform's prioritized display controller chain.
pub fn display_controller_chain() -> DisplayChain {
    if cfg!(target_os = "macos") {
        DisplayChain::new(vec![Box::new(macos::MacDisplayController)])
    } else {
        DisplayChain::new(vec![
            Box::new(omarchy::OmarchyDisplayController),
            Box::new(hyprland::HyprlandDisplayController),
        ])
    }
}

/// Build the platform's prioritized screen locker list.
pub fn screen_locker_adapters() -> Vec<Box<dyn ScreenLocker>> {
    if cfg!(target_os = "macos") {
        vec![Box::new(macos::MacScreenLocker)]
    } else {
        vec![
            Box::new(linux::SwaylockLocker),
            Box::new(omarchy::OmarchyScreenLocker),
            Box::new(linux::LoginctlLocker),
            Box::new(linux::XdgScreensaverLocker),
        ]
    }
}

/// Build the platform's prioritized focus tracker list.
pub fn focus_tracker_adapters() -> Vec<Box<dyn FocusTracker>> {
    if cfg!(target_os = "macos") {
        vec![Box::new(macos::MacFocusTracker)]
    } else {
        vec![
            Box::new(hyprland::HyprlandFocusTracker),
            Box::new(linux::XdotoolFocusTracker),
        ]
    }
}

/// Build the platform's prioritized terminal font controller list.
pub fn font_controller_adapters() -> Vec<Box<dyn FontController>> {
    if cfg!(target_os = "macos") {
        vec![
            Box::new(rex::RexFontController::new()),
            Box::new(ghostty::GhosttyFontController::new()),
            Box::new(macos::MacKeystrokeFontController::new()),
        ]
    } else {
        vec![
            Box::new(rex::RexFontController::new()),
            Box::new(linux::WaylandWtypeFontController::new()),
        ]
    }
}

pub fn command_exists(name: &str) -> bool {
    let Some(path_var) = std::env::var_os("PATH") else {
        return false;
    };
    for dir in std::env::split_paths(&path_var) {
        if is_executable(&dir.join(name)) {
            return true;
        }
    }
    false
}

pub fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path)
            .map(|m| m.is_file() && (m.permissions().mode() & 0o111 != 0))
            .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    struct MockInhibitor {
        name: &'static str,
        should_start: bool,
        alive: bool,
        log: Arc<Mutex<Vec<String>>>,
    }

    impl SleepInhibitor for MockInhibitor {
        fn name(&self) -> &'static str {
            self.name
        }

        fn start(
            &mut self,
            _mode: InhibitMode,
            _duration: Option<Duration>,
            _reason: &str,
        ) -> bool {
            if self.should_start {
                self.log
                    .lock()
                    .unwrap()
                    .push(format!("start:{}", self.name));
            }
            self.should_start
        }

        fn is_alive(&mut self) -> bool {
            self.alive
        }

        fn stop(&mut self) {
            self.log.lock().unwrap().push(format!("stop:{}", self.name));
        }
    }

    #[test]
    fn composite_inhibitor_starts_active_adapters_and_stops_in_reverse_order() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let adapters: Vec<Box<dyn SleepInhibitor>> = vec![
            Box::new(MockInhibitor {
                name: "systemd",
                should_start: true,
                alive: true,
                log: Arc::clone(&log),
            }),
            Box::new(MockInhibitor {
                name: "omarchy",
                should_start: false,
                alive: true,
                log: Arc::clone(&log),
            }),
            Box::new(MockInhibitor {
                name: "hyprland",
                should_start: true,
                alive: true,
                log: Arc::clone(&log),
            }),
        ];

        let mut guard =
            CompositeInhibitor::start_all(adapters, InhibitMode::DisplayAndSystem, None, "redpill");
        assert_eq!(guard.active_names(), vec!["systemd", "hyprland"]);
        assert!(guard.is_alive());
        guard.stop();
        // Calling stop twice is idempotent.
        guard.stop();

        assert_eq!(
            *log.lock().unwrap(),
            vec![
                "start:systemd",
                "start:hyprland",
                "stop:hyprland",
                "stop:systemd"
            ]
        );
    }

    struct MockDisplay {
        name: &'static str,
        available: bool,
        asleep: Option<bool>,
        fail_sleep: bool,
        events: Arc<Mutex<Vec<String>>>,
    }

    impl DisplayController for MockDisplay {
        fn name(&self) -> &'static str {
            self.name
        }
        fn is_available(&self) -> bool {
            self.available
        }
        fn sleep_displays(&self) -> Result<()> {
            self.events
                .lock()
                .unwrap()
                .push(format!("sleep:{}", self.name));
            if self.fail_sleep {
                bail!("failed");
            }
            Ok(())
        }
        fn wake_displays(&self) -> bool {
            self.events
                .lock()
                .unwrap()
                .push(format!("wake:{}", self.name));
            true
        }
        fn is_asleep(&self) -> Option<bool> {
            self.asleep
        }
    }

    #[test]
    fn display_chain_falls_back_cleanly_for_sleep_wake_and_query() {
        let events = Arc::new(Mutex::new(Vec::new()));
        let chain = DisplayChain::new(vec![
            Box::new(MockDisplay {
                name: "omarchy",
                available: true,
                asleep: None, // Omarchy delegates sleep query to Hyprland
                fail_sleep: true,
                events: Arc::clone(&events),
            }),
            Box::new(MockDisplay {
                name: "hyprland",
                available: true,
                asleep: Some(true),
                fail_sleep: false,
                events: Arc::clone(&events),
            }),
        ]);

        chain.sleep_displays().unwrap();
        assert_eq!(chain.is_asleep(), Some(true));
        chain.wake_displays();

        // Wake targets the backend that actually slept the displays (hyprland).
        assert_eq!(
            *events.lock().unwrap(),
            vec!["sleep:omarchy", "sleep:hyprland", "wake:hyprland"]
        );
    }
}
