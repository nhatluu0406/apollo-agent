//! Test-only diagnostics I/O hooks (enabled with `diag-io-test-hooks`).

#![cfg(feature = "diag-io-test-hooks")]

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Mutex;

pub const DIAG_TEST_PIPE_NAME: &str = r"\\.\pipe\apollo-diag-test-block";

pub static BLOCKING_PIPE: AtomicBool = AtomicBool::new(false);
pub static PREF_READBACK_MISMATCH: AtomicBool = AtomicBool::new(false);
pub static PIPE_IO_PENDING: AtomicBool = AtomicBool::new(false);
/// When set, the next slot create plants this path as a hard link first.
pub static SLOT_RACE_SENTINEL: Mutex<Option<PathBuf>> = Mutex::new(None);

pub fn take_slot_race_sentinel() -> Option<PathBuf> {
    SLOT_RACE_SENTINEL
        .lock()
        .ok()
        .and_then(|mut slot| slot.take())
}
