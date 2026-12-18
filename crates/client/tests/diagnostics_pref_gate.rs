//! Windows-focused diagnostics preference gate tests (O1.2a.2).

#![cfg(windows)]

use std::os::windows::prelude::OsStrExt;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::Duration;

use apollo_client::diagnostics::{
    append_gate_check, create_new_pref, pref_path, try_update_pref_once, update_pref_exclusive,
    with_append_gate, ExclusiveUpdateResult, GateOutcome, PrefEpoch, TEST_APPEND_GATE_HELD,
    TEST_APPEND_STALL_MS,
};
use apollo_client::profile::win::create_protected_directory;
use apollo_core::diagnostics::{PrefRecord, PrefState, PrefWriter};
use tempfile::TempDir;
use windows::core::PCWSTR;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FlushFileBuffers, WriteFile, FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ,
    FILE_GENERIC_WRITE, FILE_SHARE_MODE, OPEN_EXISTING,
};

fn stage_profile_root() -> TempDir {
    let dir = TempDir::new().expect("tempdir");
    create_protected_directory(dir.path()).expect("root");
    dir
}

fn write_on_pref(root: &Path, secs: u32) {
    let bytes = PrefRecord::encode_on_runner_init(secs);
    create_new_pref(&pref_path(root), &bytes).expect("create pref");
}

fn epoch_on(secs: u32, generation: u32) -> PrefEpoch {
    PrefEpoch {
        state: PrefState::On,
        updated_utc_secs: secs,
        generation,
    }
}

#[test]
fn exclusive_off_waits_for_contended_handle_then_confirms() {
    let dir = stage_profile_root();
    write_on_pref(dir.path(), 1);
    let path = pref_path(dir.path());
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let blocker = thread::spawn(move || {
        let handle = unsafe {
            CreateFileW(
                PCWSTR(wide.as_ptr()),
                FILE_GENERIC_READ.0,
                FILE_SHARE_MODE(0),
                None,
                OPEN_EXISTING,
                FILE_FLAG_OPEN_REPARSE_POINT,
                None,
            )
        }
        .expect("blocker open");
        thread::sleep(Duration::from_millis(250));
        unsafe {
            windows::Win32::Foundation::CloseHandle(HANDLE(handle.0)).ok();
        }
    });
    thread::sleep(Duration::from_millis(30));
    let off = PrefRecord {
        state: PrefState::Off,
        updated_utc_secs: 0,
        writer: PrefWriter::Desktop,
        generation: 0,
    };
    assert_eq!(
        try_update_pref_once(&path, off, 2),
        ExclusiveUpdateResult::SharingExhausted
    );
    let _ = blocker.join();
    let second = update_pref_exclusive(&path, off, 3);
    match second {
        ExclusiveUpdateResult::Confirmed(epoch) => {
            assert_eq!(epoch.state, PrefState::Off);
            assert_eq!(epoch.updated_utc_secs, 3);
        }
        other => panic!("expected confirmed off, got {other:?}"),
    }
    assert!(matches!(
        append_gate_check(&path).expect("gate"),
        GateOutcome::DropOffOrInvalid
    ));
}

#[test]
fn stalled_append_gate_serializes_with_update() {
    let dir = stage_profile_root();
    write_on_pref(dir.path(), 5);
    TEST_APPEND_STALL_MS.store(200, Ordering::SeqCst);
    let path = pref_path(dir.path());
    let path2 = path.clone();
    let append = thread::spawn(move || {
        let _ = with_append_gate(&path2, epoch_on(5, 1), || ());
    });
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while !TEST_APPEND_GATE_HELD.load(Ordering::SeqCst) {
        assert!(std::time::Instant::now() < deadline);
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        try_update_pref_once(
            &path,
            PrefRecord {
                state: PrefState::Off,
                updated_utc_secs: 0,
                writer: PrefWriter::Desktop,
                generation: 0,
            },
            6,
        ),
        ExclusiveUpdateResult::SharingExhausted
    );
    let _ = append.join();
    TEST_APPEND_STALL_MS.store(0, Ordering::SeqCst);
}

#[test]
fn no_append_after_off_even_if_queued_with_old_epoch() {
    let dir = stage_profile_root();
    write_on_pref(dir.path(), 10);
    let path = pref_path(dir.path());
    let off_rec = PrefRecord {
        state: PrefState::Off,
        updated_utc_secs: 0,
        writer: PrefWriter::Desktop,
        generation: 0,
    };
    let off = update_pref_exclusive(&path, off_rec, 11);
    assert!(matches!(off, ExclusiveUpdateResult::Confirmed(_)));
    let wrote = with_append_gate(&path, epoch_on(10, 1), || true).expect("gate call");
    assert!(wrote.is_none());
}

#[test]
fn invalid_crc_means_off_for_append() {
    let dir = stage_profile_root();
    write_on_pref(dir.path(), 1);
    let path = pref_path(dir.path());
    let mut bytes = std::fs::read(&path).expect("read");
    bytes[9] ^= 0x1;
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let handle = unsafe {
        CreateFileW(
            PCWSTR(wide.as_ptr()),
            (FILE_GENERIC_READ | FILE_GENERIC_WRITE).0,
            FILE_SHARE_MODE(0),
            None,
            OPEN_EXISTING,
            FILE_FLAG_OPEN_REPARSE_POINT,
            None,
        )
    }
    .expect("open");
    unsafe {
        let mut written = 0u32;
        WriteFile(HANDLE(handle.0), Some(&bytes), Some(&mut written), None).expect("write");
        FlushFileBuffers(HANDLE(handle.0)).expect("flush");
        windows::Win32::Foundation::CloseHandle(HANDLE(handle.0)).ok();
    }
    assert!(matches!(
        append_gate_check(&path).expect("gate"),
        GateOutcome::DropOffOrInvalid
    ));
}

#[test]
fn reenable_does_not_accept_stale_on_epoch() {
    let dir = stage_profile_root();
    write_on_pref(dir.path(), 100);
    let path = pref_path(dir.path());
    let off_rec = PrefRecord {
        state: PrefState::Off,
        updated_utc_secs: 0,
        writer: PrefWriter::Desktop,
        generation: 0,
    };
    let on_rec = PrefRecord {
        state: PrefState::On,
        updated_utc_secs: 0,
        writer: PrefWriter::Desktop,
        generation: 0,
    };
    let _ = update_pref_exclusive(&path, off_rec, 101);
    let _ = update_pref_exclusive(&path, on_rec, 102);
    let stale = with_append_gate(&path, epoch_on(102, 1), || true).expect("gate");
    assert!(stale.is_none());
    let current = with_append_gate(&path, epoch_on(102, 3), || true).expect("gate");
    assert!(current.is_some());
}

#[test]
fn same_utc_second_new_generation_rejects_stale_queue_epoch() {
    let dir = stage_profile_root();
    write_on_pref(dir.path(), 50);
    let path = pref_path(dir.path());
    let off = PrefRecord {
        state: PrefState::Off,
        updated_utc_secs: 0,
        writer: PrefWriter::Desktop,
        generation: 0,
    };
    let on = PrefRecord {
        state: PrefState::On,
        updated_utc_secs: 0,
        writer: PrefWriter::Desktop,
        generation: 0,
    };
    let ts = 77;
    assert!(matches!(
        update_pref_exclusive(&path, off, ts),
        ExclusiveUpdateResult::Confirmed(_)
    ));
    assert!(matches!(
        update_pref_exclusive(&path, on, ts),
        ExclusiveUpdateResult::Confirmed(_)
    ));
    assert!(with_append_gate(&path, epoch_on(ts, 1), || true)
        .expect("gate")
        .is_none());
    assert!(with_append_gate(&path, epoch_on(ts, 3), || true)
        .expect("gate")
        .is_some());
}

#[test]
fn trailing_bytes_reject_append_and_exclusive_update() {
    use std::io::Write;

    let dir = stage_profile_root();
    write_on_pref(dir.path(), 1);
    let path = pref_path(dir.path());
    {
        let mut extra = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .expect("append trailer");
        extra.write_all(b"TRAIL").expect("trailer");
    }
    let before = std::fs::read(&path).expect("read oversized pref");
    assert!(before.len() > 64);
    assert!(matches!(
        append_gate_check(&path).expect("gate"),
        GateOutcome::DropOffOrInvalid
    ));
    let off = PrefRecord {
        state: PrefState::Off,
        writer: PrefWriter::Desktop,
        updated_utc_secs: 2,
        generation: 1,
    };
    assert!(matches!(
        try_update_pref_once(&path, off, 2),
        ExclusiveUpdateResult::IoFailed
    ));
    assert_eq!(std::fs::read(&path).unwrap(), before);
}

#[test]
fn generation_overflow_does_not_confirm() {
    let dir = stage_profile_root();
    let bytes = PrefRecord::encode(PrefState::On, PrefWriter::RunnerInit, 1, u32::MAX);
    create_new_pref(&pref_path(dir.path()), &bytes).expect("pref");
    let path = pref_path(dir.path());
    let before = std::fs::read(&path).unwrap();
    let off = PrefRecord {
        state: PrefState::Off,
        writer: PrefWriter::Desktop,
        updated_utc_secs: 2,
        generation: u32::MAX,
    };
    assert!(matches!(
        try_update_pref_once(&path, off, 2),
        ExclusiveUpdateResult::IoFailed
    ));
    assert_eq!(std::fs::read(&path).unwrap(), before);
}
