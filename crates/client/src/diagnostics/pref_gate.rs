//! Windows share-mode gate for `diagnostics.pref`.

use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};

use apollo_core::diagnostics::{PrefDecodeError, PrefRecord, PrefState, PREF_RECORD_LEN};

use crate::error::ClientError;

/// Test hook: while > 0, append gate blocks after opening the preference handle.
pub static TEST_APPEND_STALL_MS: AtomicU32 = AtomicU32::new(0);
/// Test hook: set after the read gate opens the preference file.
pub static TEST_APPEND_GATE_HELD: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PrefEpoch {
    pub state: PrefState,
    pub updated_utc_secs: u32,
    pub generation: u32,
}

impl PrefEpoch {
    pub fn from_record(record: PrefRecord) -> Self {
        Self {
            state: record.state,
            updated_utc_secs: record.updated_utc_secs,
            generation: record.generation,
        }
    }

    pub fn allows_append(self) -> bool {
        self.state == PrefState::On
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GateOutcome {
    Append { epoch: PrefEpoch },
    DropSharingConflict,
    DropOffOrInvalid,
}

#[cfg(windows)]
pub fn append_gate_check(path: &Path) -> Result<GateOutcome, ClientError> {
    use crate::profile::win::HandleGuard;

    let handle = match super::pref_win::open_pref_read_gate(path) {
        Ok(h) => h,
        Err(e) if e.code() == "diagnostics_pref_sharing" => {
            return Ok(GateOutcome::DropSharingConflict);
        }
        Err(e) if e.code() == "diagnostics_pref_missing" => {
            return Ok(GateOutcome::DropOffOrInvalid);
        }
        Err(e) => return Err(e),
    };
    let _guard = HandleGuard(handle);
    stall_if_requested();
    let record = match super::pref_win::read_pref_handle(handle) {
        Ok(r) => r,
        Err(_) => return Ok(GateOutcome::DropOffOrInvalid),
    };
    let epoch = PrefEpoch::from_record(record);
    if epoch.allows_append() {
        Ok(GateOutcome::Append { epoch })
    } else {
        Ok(GateOutcome::DropOffOrInvalid)
    }
}

#[cfg(not(windows))]
pub fn append_gate_check(_path: &Path) -> Result<GateOutcome, ClientError> {
    Ok(GateOutcome::DropOffOrInvalid)
}

/// Runs `append` while a validated read-only preference handle stays open through the log write.
#[cfg(windows)]
pub fn with_append_gate<R>(
    path: &Path,
    expected: PrefEpoch,
    append: impl FnOnce() -> R,
) -> Result<Option<R>, ClientError> {
    use crate::profile::win::HandleGuard;

    let handle = match super::pref_win::open_pref_read_gate(path) {
        Ok(h) => h,
        Err(e) if e.code() == "diagnostics_pref_sharing" => return Ok(None),
        Err(e) if e.code() == "diagnostics_pref_missing" => return Ok(None),
        Err(e) => return Err(e),
    };
    let _guard = HandleGuard(handle);
    stall_if_requested();
    let record = match super::pref_win::read_pref_handle(handle) {
        Ok(r) => r,
        Err(_) => return Ok(None),
    };
    let epoch = PrefEpoch::from_record(record);
    if epoch != expected || !epoch.allows_append() {
        return Ok(None);
    }
    Ok(Some(append()))
}

#[cfg(not(windows))]
pub fn with_append_gate<R>(
    _path: &Path,
    _expected: PrefEpoch,
    _append: impl FnOnce() -> R,
) -> Result<Option<R>, ClientError> {
    Ok(None)
}

/// Runs `append` while On; does not match generation (bootstrap events only).
#[cfg(windows)]
pub fn with_append_gate_on<R>(
    path: &Path,
    append: impl FnOnce(PrefEpoch) -> R,
) -> Result<Option<R>, ClientError> {
    use crate::profile::win::HandleGuard;

    let handle = match super::pref_win::open_pref_read_gate(path) {
        Ok(h) => h,
        Err(e) if e.code() == "diagnostics_pref_sharing" => return Ok(None),
        Err(e) if e.code() == "diagnostics_pref_missing" => return Ok(None),
        Err(e) => return Err(e),
    };
    let _guard = HandleGuard(handle);
    stall_if_requested();
    let record = match super::pref_win::read_pref_handle(handle) {
        Ok(r) => r,
        Err(_) => return Ok(None),
    };
    let epoch = PrefEpoch::from_record(record);
    if !epoch.allows_append() {
        return Ok(None);
    }
    Ok(Some(append(epoch)))
}

#[cfg(not(windows))]
pub fn with_append_gate_on<R>(
    _path: &Path,
    _append: impl FnOnce(PrefEpoch) -> R,
) -> Result<Option<R>, ClientError> {
    Ok(None)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExclusiveUpdateResult {
    Confirmed(PrefEpoch),
    SharingExhausted,
    IoFailed,
}

#[cfg(windows)]
pub fn try_update_pref_once(
    path: &Path,
    record: PrefRecord,
    updated_utc_secs: u32,
) -> ExclusiveUpdateResult {
    match super::pref_win::try_exclusive_update(path, record.state, record.writer, updated_utc_secs)
    {
        Ok(epoch) => ExclusiveUpdateResult::Confirmed(PrefEpoch::from_record(epoch)),
        Err(e) if e.code() == "diagnostics_pref_sharing" => ExclusiveUpdateResult::SharingExhausted,
        Err(_) => ExclusiveUpdateResult::IoFailed,
    }
}

#[cfg(not(windows))]
pub fn try_update_pref_once(
    _path: &Path,
    _record: PrefRecord,
    _updated_utc_secs: u32,
) -> ExclusiveUpdateResult {
    ExclusiveUpdateResult::IoFailed
}

#[cfg(windows)]
pub fn update_pref_exclusive(
    path: &Path,
    record: PrefRecord,
    updated_utc_secs: u32,
) -> ExclusiveUpdateResult {
    use std::thread;
    use std::time::Duration;

    const MAX_TRIES: u32 = 20;
    const RETRY_MS: u64 = 50;
    for attempt in 0..MAX_TRIES {
        match super::pref_win::try_exclusive_update(
            path,
            record.state,
            record.writer,
            updated_utc_secs,
        ) {
            Ok(epoch) => return ExclusiveUpdateResult::Confirmed(PrefEpoch::from_record(epoch)),
            Err(e) if e.code() == "diagnostics_pref_sharing" => {
                if attempt + 1 == MAX_TRIES {
                    return ExclusiveUpdateResult::SharingExhausted;
                }
                thread::sleep(Duration::from_millis(RETRY_MS));
            }
            Err(_) => return ExclusiveUpdateResult::IoFailed,
        }
    }
    ExclusiveUpdateResult::SharingExhausted
}

#[cfg(not(windows))]
pub fn update_pref_exclusive(
    _path: &Path,
    _record: PrefRecord,
    _updated_utc_secs: u32,
) -> ExclusiveUpdateResult {
    ExclusiveUpdateResult::IoFailed
}

pub fn decode_pref_bytes(bytes: &[u8]) -> Result<PrefRecord, PrefDecodeError> {
    PrefRecord::decode(bytes)
}

pub fn pref_path(root: &Path) -> std::path::PathBuf {
    root.join("diagnostics.pref")
}

fn stall_if_requested() {
    let ms = TEST_APPEND_STALL_MS.load(Ordering::SeqCst);
    if ms > 0 {
        TEST_APPEND_GATE_HELD.store(true, Ordering::SeqCst);
        std::thread::sleep(std::time::Duration::from_millis(u64::from(ms)));
        TEST_APPEND_GATE_HELD.store(false, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn epoch_on_allows_append() {
        assert!(PrefEpoch {
            state: PrefState::On,
            updated_utc_secs: 1,
            generation: 1,
        }
        .allows_append());
        assert!(!PrefEpoch {
            state: PrefState::Off,
            updated_utc_secs: 1,
            generation: 1,
        }
        .allows_append());
    }
}
