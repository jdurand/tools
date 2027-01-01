//! High-level RAII sleep inhibitor built on the modular platform adapters.

pub use crate::platform::InhibitMode;
use crate::platform::{sleep_inhibitor_adapters, CompositeInhibitor, SleepInhibitor};
use std::time::Duration;

pub struct InhibitorGuard {
    inner: CompositeInhibitor,
}

impl InhibitorGuard {
    pub fn start(mode: InhibitMode, duration: Option<Duration>, reason: &str) -> Self {
        Self::start_with_adapters(sleep_inhibitor_adapters(), mode, duration, reason)
    }

    pub fn start_with_adapters(
        adapters: Vec<Box<dyn SleepInhibitor>>,
        mode: InhibitMode,
        duration: Option<Duration>,
        reason: &str,
    ) -> Self {
        Self {
            inner: CompositeInhibitor::start_all(adapters, mode, duration, reason),
        }
    }

    pub fn active_adapters(&self) -> Vec<&'static str> {
        self.inner.active_names()
    }

    pub fn is_alive(&mut self) -> bool {
        self.inner.is_alive()
    }

    pub fn stop(&mut self) {
        self.inner.stop();
    }
}
