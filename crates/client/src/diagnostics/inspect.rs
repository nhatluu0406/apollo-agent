//! Read-only inspection of `diagnostics.pref` and the explicit Settings choice that recreates a
//! missing one (O1.3). Writers keep using the append gate; this only reports what that gate sees.

use std::path::Path;

use super::pref_gate::PrefEpoch;
use apollo_core::diagnostics::PrefState;

/// What the append gate would find in `diagnostics.pref`. Anything but `Valid` with `On` collects
/// nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrefReading {
    Valid(PrefEpoch),
    /// No file. Collection stays off until the owner chooses On or Off in Settings.
    Missing,
    /// Another handle denies reading, normally an update in progress.
    Busy,
    /// Not a regular, owner-only file with one link, or the handle could not be opened.
    Unsafe,
    /// The record fails validation or could not be read.
    Invalid,
}

/// How often a busy preference is read again before reporting `Busy`.
const BUSY_TRIES: u32 = 10;
const BUSY_WAIT_MS: u64 = 30;

/// Inspect once.
#[cfg(windows)]
pub fn inspect_pref(path: &Path) -> PrefReading {
    use super::pref_win::{open_pref_read_gate, read_pref_handle};
    use crate::profile::win::{
        verify_link_count_one, verify_owner_and_dacl, verify_regular_file, HandleGuard,
    };

    match std::fs::symlink_metadata(path) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return PrefReading::Missing,
        Err(_) => return PrefReading::Unsafe,
        Ok(_) => {}
    }
    let handle = match open_pref_read_gate(path) {
        Ok(handle) => handle,
        Err(err) if err.code() == "diagnostics_pref_sharing" => return PrefReading::Busy,
        Err(err) if err.code() == "diagnostics_pref_missing" => return PrefReading::Missing,
        Err(_) => return PrefReading::Unsafe,
    };
    let guard = HandleGuard(handle);
    let safe = verify_regular_file(guard.0).is_ok()
        && verify_owner_and_dacl(guard.0).is_ok()
        && verify_link_count_one(guard.0).is_ok();
    if !safe {
        return PrefReading::Unsafe;
    }
    match read_pref_handle(guard.0) {
        Ok(record) => PrefReading::Valid(PrefEpoch::from_record(record)),
        Err(_) => PrefReading::Invalid,
    }
}

#[cfg(not(windows))]
pub fn inspect_pref(_path: &Path) -> PrefReading {
    PrefReading::Unsafe
}

/// Inspect, reading a busy preference again for a short while.
pub fn inspect_pref_settled(path: &Path) -> PrefReading {
    let mut reading = inspect_pref(path);
    for _ in 1..BUSY_TRIES {
        if reading != PrefReading::Busy {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(BUSY_WAIT_MS));
        reading = inspect_pref(path);
    }
    reading
}

/// Create a missing preference with the owner's explicit choice. It never replaces a file: when one
/// appeared meanwhile, or the new record does not read back, this fails and the caller reports
/// what the file now holds.
#[cfg(windows)]
pub fn create_explicit_pref(
    path: &Path,
    state: PrefState,
    updated_utc_secs: u32,
) -> Option<PrefEpoch> {
    use apollo_core::diagnostics::{PrefRecord, PrefWriter};

    let bytes = PrefRecord::encode(state, PrefWriter::Desktop, updated_utc_secs, 1);
    super::pref_win::create_new_pref(path, &bytes).ok()?;
    let expected = PrefEpoch {
        state,
        updated_utc_secs,
        generation: 1,
    };
    match inspect_pref_settled(path) {
        PrefReading::Valid(epoch) if epoch == expected => Some(epoch),
        _ => None,
    }
}

#[cfg(not(windows))]
pub fn create_explicit_pref(
    _path: &Path,
    _state: PrefState,
    _updated_utc_secs: u32,
) -> Option<PrefEpoch> {
    None
}
