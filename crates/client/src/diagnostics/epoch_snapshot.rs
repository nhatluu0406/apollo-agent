//! Worker-published preference epoch for producer threads (no `diagnostics.pref` reads).

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;

use apollo_core::diagnostics::PrefState;

use super::pref_gate::PrefEpoch;

#[derive(Clone)]
pub struct EpochSnapshot {
    on: Arc<AtomicBool>,
    generation: Arc<AtomicU32>,
    updated_utc_secs: Arc<AtomicU32>,
}

impl EpochSnapshot {
    pub fn new() -> Self {
        Self {
            on: Arc::new(AtomicBool::new(false)),
            generation: Arc::new(AtomicU32::new(0)),
            updated_utc_secs: Arc::new(AtomicU32::new(0)),
        }
    }

    pub fn publish(&self, epoch: PrefEpoch) {
        self.on
            .store(epoch.state == PrefState::On, Ordering::Release);
        self.generation
            .store(epoch.generation, Ordering::Release);
        self.updated_utc_secs
            .store(epoch.updated_utc_secs, Ordering::Release);
    }

    pub fn load(&self) -> PrefEpoch {
        PrefEpoch {
            state: if self.on.load(Ordering::Acquire) {
                PrefState::On
            } else {
                PrefState::Off
            },
            generation: self.generation.load(Ordering::Acquire),
            updated_utc_secs: self.updated_utc_secs.load(Ordering::Acquire),
        }
    }
}

impl Default for EpochSnapshot {
    fn default() -> Self {
        Self::new()
    }
}