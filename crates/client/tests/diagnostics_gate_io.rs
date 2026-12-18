//! Windows diagnostics I/O probes (O1.2a.2 T1, T3–T5).

#![cfg(all(windows, feature = "diag-io-test-hooks"))]

use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use apollo_client::diagnostics::{
    DiagnosticsProducer,
    create_new_pref, pref_path, read_pref_epoch, try_update_pref_once, DiagnosticsSink,
    ExclusiveUpdateResult, FileWriterConfig, DIAG_TEST_PIPE_NAME, MAX_SLOT_BYTES,
    TEST_APPEND_GATE_HELD, TEST_APPEND_STALL_MS, TEST_BLOCKING_PIPE, TEST_PIPE_IO_PENDING,
};
use apollo_client::profile::win::{create_new_protected_file, create_protected_directory};
use apollo_core::diagnostics::{
    DiagComponent, DiagEvent, DiagEventName, DiagFields, PrefRecord, PrefState, PrefWriter,
};
use tempfile::TempDir;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows::Win32::Storage::FileSystem::PIPE_ACCESS_INBOUND;
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, PIPE_TYPE_BYTE, PIPE_WAIT,
};

fn stage_on(root: &Path) -> PrefRecord {
    create_protected_directory(root).expect("root");
    let bytes = PrefRecord::encode_on_runner_init(1);
    create_new_pref(&pref_path(root), &bytes).expect("pref");
    PrefRecord::decode(&bytes).expect("decode")
}

fn start_pipe_server(ready: Arc<AtomicBool>) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        use std::os::windows::ffi::OsStrExt;
        let wide: Vec<u16> = DIAG_TEST_PIPE_NAME.encode_utf16().chain([0]).collect();
        let handle = unsafe {
            CreateNamedPipeW(
                PCWSTR(wide.as_ptr()),
                PIPE_ACCESS_INBOUND,
                PIPE_TYPE_BYTE | PIPE_WAIT,
                1,
                4096,
                4096,
                0,
                None,
            )
        };
        assert_ne!(handle, INVALID_HANDLE_VALUE);
        ready.store(true, Ordering::SeqCst);
        unsafe {
            let _ = ConnectNamedPipe(handle, None);
        }
        loop {
            thread::sleep(Duration::from_millis(100));
        }
        #[allow(unreachable_code)]
        unsafe {
            let _ = CloseHandle(handle);
        }
    })
}

fn wait_until(timeout: Duration, mut f: impl FnMut() -> bool) -> bool {
    let start = Instant::now();
    while start.elapsed() < timeout {
        if f() {
            return true;
        }
        thread::sleep(Duration::from_millis(10));
    }
    false
}


#[test]
fn t1_pipe_stall_off_unconfirmed_and_shutdown_while_pending() {
    let dir = TempDir::new().unwrap();
    stage_on(dir.path());
    let server_ready = Arc::new(AtomicBool::new(false));
    let _server = start_pipe_server(Arc::clone(&server_ready));
    assert!(wait_until(Duration::from_secs(5), || server_ready
        .load(Ordering::SeqCst)));

    let epoch = read_pref_epoch(&pref_path(dir.path())).unwrap();
    let (mut sink, producer) = DiagnosticsSink::start(
        dir.path().to_path_buf(),
        FileWriterConfig {
            prefix: "runner",
            slots: 4,
        },
        true,
        epoch,
    )
    .expect("sink");
    let pref = pref_path(dir.path());
    let off_record = PrefRecord {
        state: PrefState::Off,
        writer: PrefWriter::Desktop,
        updated_utc_secs: epoch.updated_utc_secs + 1,
        generation: epoch.generation,
    };

    TEST_APPEND_STALL_MS.store(3_000, Ordering::SeqCst);
    TEST_APPEND_GATE_HELD.store(false, Ordering::SeqCst);
    producer.try_emit_with_epoch(
        epoch,
        &DiagEvent {
            v: DiagEvent::SCHEMA_V,
            ts: "2026-01-01T00:00:00.000Z".into(),
            c: DiagComponent::Runner,
            ev: DiagEventName::SinkDropped,
            fields: DiagFields::default(),
        },
    );
    assert!(wait_until(Duration::from_secs(5), || {
        TEST_APPEND_GATE_HELD.load(Ordering::SeqCst)
    }));
    assert!(matches!(
        try_update_pref_once(&pref, off_record, epoch.updated_utc_secs + 1),
        ExclusiveUpdateResult::SharingExhausted
    ));
    TEST_APPEND_STALL_MS.store(0, Ordering::SeqCst);

    TEST_PIPE_IO_PENDING.store(false, Ordering::SeqCst);
    TEST_BLOCKING_PIPE.store(true, Ordering::SeqCst);
    producer.try_emit_with_epoch(
        epoch,
        &DiagEvent {
            v: DiagEvent::SCHEMA_V,
            ts: "2026-01-01T00:00:01.000Z".into(),
            c: DiagComponent::Runner,
            ev: DiagEventName::SinkDropped,
            fields: DiagFields {
                count: Some(2),
                ..Default::default()
            },
        },
    );
    assert!(wait_until(Duration::from_secs(5), || {
        TEST_PIPE_IO_PENDING.load(Ordering::SeqCst)
    }));

    let shutdown_done = Arc::new(AtomicBool::new(false));
    let done2 = Arc::clone(&shutdown_done);
    let mut sink = sink;
    let shutdown_started = Instant::now();
    let shutdown_thread = thread::spawn(move || {
        sink.shutdown();
        done2.store(true, Ordering::SeqCst);
    });
    assert!(wait_until(Duration::from_secs(20), || {
        TEST_PIPE_IO_PENDING.load(Ordering::SeqCst) && shutdown_done.load(Ordering::SeqCst)
    }));
    assert!(shutdown_started.elapsed() < Duration::from_secs(30));
    shutdown_thread.join().expect("join shutdown");
    TEST_BLOCKING_PIPE.store(false, Ordering::SeqCst);
    TEST_PIPE_IO_PENDING.store(false, Ordering::SeqCst);

    assert!(matches!(
        try_update_pref_once(&pref, off_record, epoch.updated_utc_secs + 2),
        ExclusiveUpdateResult::Confirmed(_)
    ));
}

#[test]
fn t4_off_invalid_missing_create_no_logs() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    create_protected_directory(root).expect("root");
    let bytes = PrefRecord::encode(PrefState::Off, PrefWriter::Desktop, 1, 1);
    create_new_pref(&pref_path(root), &bytes).expect("pref");
    let epoch = read_pref_epoch(&pref_path(root)).unwrap();
    let (sink, producer) = DiagnosticsSink::start(
        root.to_path_buf(),
        FileWriterConfig {
            prefix: "runner",
            slots: 4,
        },
        true,
        epoch,
    )
    .expect("sink");
    let event = DiagEvent {
        v: DiagEvent::SCHEMA_V,
        ts: "2026-01-01T00:00:00.000Z".into(),
        c: DiagComponent::Runner,
        ev: DiagEventName::SinkDropped,
        fields: DiagFields::default(),
    };
    producer.try_emit_with_epoch(epoch, &event);
    thread::sleep(Duration::from_millis(200));
    drop(sink);
    assert!(!root.join("logs").exists());

    let dir2 = TempDir::new().unwrap();
    let root2 = dir2.path();
    create_protected_directory(root2).expect("root2");
    let on = PrefRecord::encode_on_runner_init(2);
    create_new_pref(&pref_path(root2), &on).expect("pref2");
    let epoch2 = read_pref_epoch(&pref_path(root2)).unwrap();
    let (desk, producer_desk) = DiagnosticsSink::start(
        root2.to_path_buf(),
        FileWriterConfig {
            prefix: "desktop",
            slots: 2,
        },
        false,
        epoch2,
    )
    .expect("desk");
    producer_desk.try_emit_with_epoch(epoch2, &event);
    thread::sleep(Duration::from_millis(200));
    drop(desk);
    assert!(!root2.join("logs").exists());
}

#[test]
fn t5_oversized_inactive_slot_truncated_under_on() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    create_protected_directory(root).expect("root");
    create_protected_directory(&root.join("logs")).expect("logs");
    let bytes = PrefRecord::encode_on_runner_init(1);
    create_new_pref(&pref_path(root), &bytes).expect("pref");
    for index in [0u32, 1, 3] {
        let p = root.join("logs").join(format!("runner.{index}.jsonl"));
        let _ = create_new_protected_file(&p);
    }
    let oversize_path = root.join("logs").join("runner.2.jsonl");
    {
        let mut f = create_new_protected_file(&oversize_path).unwrap();
        let payload = vec![b'x'; (MAX_SLOT_BYTES as usize) + 512];
        f.write_all(&payload).unwrap();
    }
    let epoch = read_pref_epoch(&pref_path(root)).unwrap();
    let (sink, producer) = DiagnosticsSink::start(
        root.to_path_buf(),
        FileWriterConfig {
            prefix: "runner",
            slots: 4,
        },
        true,
        epoch,
    )
    .expect("sink");
    let event = DiagEvent {
        v: DiagEvent::SCHEMA_V,
        ts: "2026-01-01T00:00:00.000Z".into(),
        c: DiagComponent::Runner,
        ev: DiagEventName::RunnerStart,
        fields: DiagFields::default(),
    };
    producer.try_emit_with_epoch(epoch, &event);
    thread::sleep(Duration::from_millis(400));
    drop(sink);
    for entry in std::fs::read_dir(root.join("logs")).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|e| e.to_str()) == Some("jsonl") {
            assert!(
                path.metadata().unwrap().len() <= MAX_SLOT_BYTES as u64,
                "oversize slot: {}",
                path.display()
            );
        }
    }
}

#[test]
fn t5_oversized_slot_untouched_under_off() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    create_protected_directory(root).expect("root");
    create_protected_directory(&root.join("logs")).expect("logs");
    let bytes = PrefRecord::encode(PrefState::Off, PrefWriter::Desktop, 1, 1);
    create_new_pref(&pref_path(root), &bytes).expect("pref");
    let oversize_path = root.join("logs").join("runner.0.jsonl");
    let payload_len = (MAX_SLOT_BYTES as usize) + 512;
    {
        let mut f = create_new_protected_file(&oversize_path).unwrap();
        f.write_all(&vec![b'y'; payload_len]).unwrap();
    }
    let epoch = read_pref_epoch(&pref_path(root)).unwrap();
    let (sink, producer) = DiagnosticsSink::start(
        root.to_path_buf(),
        FileWriterConfig {
            prefix: "runner",
            slots: 4,
        },
        true,
        epoch,
    )
    .expect("sink");
    let event = DiagEvent {
        v: DiagEvent::SCHEMA_V,
        ts: "2026-01-01T00:00:00.000Z".into(),
        c: DiagComponent::Runner,
        ev: DiagEventName::RunnerStart,
        fields: DiagFields::default(),
    };
    producer.try_emit_with_epoch(epoch, &event);
    thread::sleep(Duration::from_millis(200));
    drop(sink);
    assert_eq!(
        std::fs::metadata(oversize_path).unwrap().len(),
        payload_len as u64
    );
}

#[test]
fn t3_slot_directory_rejected_and_sentinel_unchanged() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let sentinel = dir.path().join("sentinel.dat");
    std::fs::write(&sentinel, b"sentinel-bytes").unwrap();
    let before = std::fs::read(&sentinel).unwrap();
    stage_on(root);
    create_protected_directory(&root.join("logs")).expect("logs");
    create_protected_directory(&root.join("logs").join("runner.0.jsonl")).expect("bad slot");
    let epoch = read_pref_epoch(&pref_path(root)).unwrap();
    let (sink, producer) = DiagnosticsSink::start(
        root.to_path_buf(),
        FileWriterConfig {
            prefix: "runner",
            slots: 4,
        },
        true,
        epoch,
    )
    .expect("sink");
    let event = DiagEvent {
        v: DiagEvent::SCHEMA_V,
        ts: "2026-01-01T00:00:00.000Z".into(),
        c: DiagComponent::Runner,
        ev: DiagEventName::SinkDropped,
        fields: DiagFields::default(),
    };
    producer.try_emit_with_epoch(epoch, &event);
    thread::sleep(Duration::from_millis(300));
    drop(sink);
    assert_eq!(std::fs::read(&sentinel).unwrap(), before);
}

#[test]
#[ignore = "T2 oplock stall reproduction requires a dedicated helper process; not run in the default gate"]
fn t2_oplock_stall_reproduction() {
    // Documented in state/reports/cursor.md: run manually with FSCTL batch oplock helper.
}
