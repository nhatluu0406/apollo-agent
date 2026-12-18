//! Windows diagnostics I/O probes (O1.2a.2 T1, T3–T5). T2/T2b live in `diagnostics_child_probes`.

#![cfg(all(windows, feature = "diag-io-test-hooks"))]

use std::ffi::OsStr;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use apollo_client::diagnostics::{
    append_gate_check, create_new_pref, pref_path, read_pref_epoch, try_update_pref_once,
    DiagnosticsProducer, DiagnosticsSink, ExclusiveUpdateResult, FileWriterConfig, GateOutcome,
    PrefEpoch, DIAG_TEST_PIPE_NAME, MAX_SLOT_BYTES, PREF_READBACK_MISMATCH, SLOT_RACE_SENTINEL,
    TEST_APPEND_GATE_HELD, TEST_APPEND_STALL_MS, TEST_BLOCKING_PIPE, TEST_PIPE_IO_PENDING,
};
use apollo_client::profile::win::{create_new_protected_file, create_protected_directory};
use apollo_core::diagnostics::{
    DiagComponent, DiagEvent, DiagEventName, DiagFields, PrefRecord, PrefState, PrefWriter,
};
use tempfile::TempDir;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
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

fn junction(link: &Path, target: &Path) {
    if link.exists() {
        if link.is_dir() {
            std::fs::remove_dir(link).unwrap();
        } else {
            std::fs::remove_file(link).unwrap();
        }
    }
    let system_root = std::env::var_os("SystemRoot").expect("SystemRoot");
    let status = Command::new(Path::new(&system_root).join(r"System32\cmd.exe"))
        .args(["/d", "/c", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .expect("mklink /J");
    assert!(
        status.success(),
        "junction {} -> {}",
        link.display(),
        target.display()
    );
}

fn try_directory_symlink(link: &Path, target: &Path) -> Result<(), &'static str> {
    if link.exists() {
        if link.is_dir() {
            std::fs::remove_dir(link).unwrap();
        } else {
            std::fs::remove_file(link).unwrap();
        }
    }
    let system_root = std::env::var_os("SystemRoot").expect("SystemRoot");
    let status = Command::new(Path::new(&system_root).join(r"System32\cmd.exe"))
        .args(["/d", "/c", "mklink", "/D"])
        .arg(link)
        .arg(target)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .expect("mklink /D");
    if status.success() {
        Ok(())
    } else {
        Err("directory_symlink_unavailable")
    }
}

fn try_file_symlink(link: &Path, target: &Path) -> Result<(), &'static str> {
    if link.exists() {
        std::fs::remove_file(link).unwrap();
    }
    let system_root = std::env::var_os("SystemRoot").expect("SystemRoot");
    let status = Command::new(Path::new(&system_root).join(r"System32\cmd.exe"))
        .args(["/d", "/c", "mklink"])
        .arg(link)
        .arg(target)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .expect("mklink file");
    if status.success() {
        Ok(())
    } else {
        Err("file_symlink_unavailable")
    }
}

fn write_sentinel(dir: &Path) -> (PathBuf, Vec<u8>) {
    let path = dir.join("sentinel.dat");
    let bytes = b"sentinel-bytes-untrusted".to_vec();
    std::fs::write(&path, &bytes).unwrap();
    (path, bytes)
}

fn jsonl_names(logs: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(logs)
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".jsonl"))
        .collect();
    names.sort();
    names
}

fn assert_no_writer_files(logs: &Path) {
    for entry in std::fs::read_dir(logs).unwrap().flatten() {
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("jsonl") {
            continue;
        }
        let meta = path.symlink_metadata().unwrap();
        assert!(
            meta.is_dir() || meta.len() == 0,
            "writer output at {}",
            path.display()
        );
    }
}

fn assert_no_jsonl(dir: &Path) {
    let found = std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .any(|entry| entry.path().extension().and_then(|ext| ext.to_str()) == Some("jsonl"));
    assert!(!found, "redirected directory gained a jsonl file");
}

fn emit_probe(producer: &DiagnosticsProducer, epoch: PrefEpoch) {
    producer.try_emit_with_epoch(
        epoch,
        &DiagEvent {
            v: DiagEvent::SCHEMA_V,
            ts: "2026-01-01T00:00:00.000Z".into(),
            c: DiagComponent::Runner,
            ev: DiagEventName::RunnerStart,
            fields: DiagFields::default(),
        },
    );
    thread::sleep(Duration::from_millis(400));
}

fn total_jsonl_bytes(logs: &Path) -> u64 {
    if !logs.is_dir() {
        return 0;
    }
    std::fs::read_dir(logs)
        .unwrap()
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|x| x.to_str()) == Some("jsonl"))
        .map(|p| p.metadata().map(|m| m.len()).unwrap_or(0))
        .sum()
}

fn assert_all_slots_within_cap(logs: &Path) {
    if !logs.is_dir() {
        return;
    }
    for entry in std::fs::read_dir(logs).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|e| e.to_str()) == Some("jsonl") {
            assert!(
                path.metadata().unwrap().len() <= MAX_SLOT_BYTES as u64,
                "cap: {}",
                path.display()
            );
        }
    }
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
    let (sink, producer) = DiagnosticsSink::start(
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
    let slot = root.join("logs").join("runner.0.jsonl");
    assert!(slot.is_dir(), "directory slot changed type");
    assert!(
        std::fs::read_dir(&slot).unwrap().next().is_none(),
        "directory slot gained entries"
    );
    assert_no_writer_files(&root.join("logs"));
}

#[test]
fn t3_logs_junction_to_sentinel_dir_unchanged() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    stage_on(root);
    let outside = root.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    let (sentinel, before) = write_sentinel(&outside);
    let logs = root.join("logs");
    junction(&logs, &outside);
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
    emit_probe(&producer, epoch);
    drop(sink);
    assert_eq!(std::fs::read(&sentinel).unwrap(), before);
    assert_no_jsonl(&outside);
}

#[test]
fn t3_logs_directory_symlink_or_skip() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    stage_on(root);
    let outside = root.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    let (sentinel, before) = write_sentinel(&outside);
    let logs = root.join("logs");
    match try_directory_symlink(&logs, &outside) {
        Ok(()) => {}
        Err(reason) => {
            println!("CONDITIONAL_SKIP {reason}");
            return;
        }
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
    emit_probe(&producer, epoch);
    drop(sink);
    assert_eq!(std::fs::read(&sentinel).unwrap(), before);
    assert_no_jsonl(&outside);
}

#[test]
fn t3_slot_hardlink_and_symlink_sentinel_unchanged() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    stage_on(root);
    create_protected_directory(&root.join("logs")).expect("logs");
    let vault = root.join("vault");
    std::fs::create_dir_all(&vault).unwrap();
    let (sentinel, before) = write_sentinel(&vault);
    let epoch = read_pref_epoch(&pref_path(root)).unwrap();

    let hard_slot = root.join("logs").join("runner.0.jsonl");
    std::fs::hard_link(&sentinel, &hard_slot).unwrap();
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
    emit_probe(&producer, epoch);
    drop(sink);
    assert_eq!(std::fs::read(&hard_slot).unwrap(), before);
    assert_eq!(std::fs::read(&sentinel).unwrap(), before);

    std::fs::remove_file(&hard_slot).ok();
    match try_file_symlink(&hard_slot, &sentinel) {
        Ok(()) => {}
        Err(reason) => {
            println!("CONDITIONAL_SKIP {reason}");
            return;
        }
    }
    let epoch2 = read_pref_epoch(&pref_path(root)).unwrap();
    let (sink2, producer2) = DiagnosticsSink::start(
        root.to_path_buf(),
        FileWriterConfig {
            prefix: "runner",
            slots: 4,
        },
        true,
        epoch2,
    )
    .expect("sink2");
    emit_probe(&producer2, epoch2);
    drop(sink2);
    assert_eq!(std::fs::read(&sentinel).unwrap(), before);
}

#[test]
fn t3_slot_everyone_ace_rejected_and_sentinel_unchanged() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    stage_on(root);
    create_protected_directory(&root.join("logs")).expect("logs");
    let slot = root.join("logs").join("runner.0.jsonl");
    create_new_protected_file(&slot).unwrap();
    let system_root = std::env::var_os("SystemRoot").expect("SystemRoot");
    let status = Command::new(Path::new(&system_root).join(r"System32\icacls.exe"))
        .args([
            slot.as_os_str(),
            OsStr::new("/grant"),
            OsStr::new("Everyone:R"),
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .expect("icacls");
    if !status.success() {
        println!("CONDITIONAL_SKIP icacls_everyone_grant_unavailable");
        return;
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
    let before_slot = std::fs::read(&slot).unwrap();
    emit_probe(&producer, epoch);
    drop(sink);
    assert_eq!(std::fs::read(&slot).unwrap(), before_slot);
    assert_eq!(
        jsonl_names(&root.join("logs")),
        vec!["runner.0.jsonl".to_string()]
    );
}

#[test]
fn t3_pref_hardlink_blocks_exclusive_update() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    stage_on(root);
    let vault = root.join("vault");
    std::fs::create_dir_all(&vault).unwrap();
    let pref = pref_path(root);
    let epoch = read_pref_epoch(&pref).unwrap();
    let shadow = vault.join("shadow.pref");
    std::fs::copy(&pref, &shadow).unwrap();
    std::fs::remove_file(&pref).unwrap();
    std::fs::hard_link(&shadow, &pref).unwrap();
    let off = PrefRecord {
        state: PrefState::Off,
        writer: PrefWriter::Desktop,
        updated_utc_secs: epoch.updated_utc_secs + 1,
        generation: epoch.generation,
    };
    let before_pref = std::fs::read(&shadow).unwrap();
    assert!(matches!(
        try_update_pref_once(&pref, off, epoch.updated_utc_secs + 1),
        ExclusiveUpdateResult::SharingExhausted | ExclusiveUpdateResult::IoFailed
    ));
    assert_eq!(std::fs::read(&shadow).unwrap(), before_pref);
    assert_eq!(std::fs::read(&pref).unwrap(), before_pref);
    assert!(
        !matches!(
            append_gate_check(&pref).unwrap(),
            GateOutcome::Append { .. }
        ),
        "append gate accepted a hard-linked preference"
    );
}

#[test]
fn t3_preexisting_slot_is_appended_not_replaced() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    stage_on(root);
    create_protected_directory(&root.join("logs")).expect("logs");
    let slot = root.join("logs").join("runner.0.jsonl");
    let marker = b"preexisting-slot-marker";
    {
        let mut f = create_new_protected_file(&slot).unwrap();
        f.write_all(marker).unwrap();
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
    emit_probe(&producer, epoch);
    drop(sink);
    let body = std::fs::read(&slot).unwrap();
    assert!(
        body.starts_with(marker),
        "an existing slot is opened and appended"
    );
}

#[test]
fn t3_create_collision_hardlink_before_create_leaves_sentinel() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    stage_on(root);
    create_protected_directory(&root.join("logs")).expect("logs");
    let vault = root.join("vault");
    std::fs::create_dir_all(&vault).unwrap();
    let (sentinel, before) = write_sentinel(&vault);
    *SLOT_RACE_SENTINEL.lock().unwrap() = Some(sentinel.clone());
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
    emit_probe(&producer, epoch);
    drop(sink);
    assert_eq!(std::fs::read(&sentinel).unwrap(), before);
    let slot = root.join("logs").join("runner.0.jsonl");
    if slot.exists() {
        assert_eq!(std::fs::read(&slot).unwrap(), before);
    }
}

#[test]
fn t3_logs_pin_denies_rename_while_writer_holds_it() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    stage_on(root);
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
    emit_probe(&producer, epoch);
    let logs = root.join("logs");
    assert!(logs.is_dir());
    assert!(
        std::fs::rename(&logs, root.join("logs-away")).is_err(),
        "pinned logs directory accepted a rename"
    );
    assert!(
        std::fs::remove_dir(&logs).is_err(),
        "pinned logs directory accepted removal"
    );
    drop(sink);
}

fn seed_slot(path: &Path, len: usize) {
    if path.exists() {
        std::fs::remove_file(path).unwrap();
    }
    let mut file = create_new_protected_file(path).unwrap();
    file.write_all(&vec![b'x'; len]).unwrap();
}

fn slot_text(path: &Path) -> String {
    if !path.exists() {
        return String::new();
    }
    String::from_utf8_lossy(&std::fs::read(path).unwrap()).into_owned()
}

fn run_writer_rotation(prefix: &'static str, slots: u32, may_create_logs: bool) {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    create_protected_directory(root).expect("root");
    create_protected_directory(&root.join("logs")).expect("logs");
    let on = PrefRecord::encode_on_runner_init(1);
    create_new_pref(&pref_path(root), &on).expect("pref");
    let logs = root.join("logs");
    let near = (MAX_SLOT_BYTES as usize) - 48;
    let slot0 = logs.join(format!("{prefix}.0.jsonl"));
    seed_slot(&slot0, near);
    let before0 = std::fs::metadata(&slot0).unwrap().len();
    let epoch = read_pref_epoch(&pref_path(root)).unwrap();
    let (sink, producer) = DiagnosticsSink::start(
        root.to_path_buf(),
        FileWriterConfig { prefix, slots },
        may_create_logs,
        epoch,
    )
    .expect("sink");
    producer.try_emit_with_epoch(
        epoch,
        &DiagEvent {
            v: DiagEvent::SCHEMA_V,
            ts: "2026-01-01T00:00:11.000Z".into(),
            c: DiagComponent::Runner,
            ev: DiagEventName::RunTransition,
            fields: DiagFields {
                count: Some(11),
                ..Default::default()
            },
        },
    );
    thread::sleep(Duration::from_millis(500));
    drop(sink);
    assert_eq!(
        std::fs::metadata(&slot0).unwrap().len(),
        before0,
        "{prefix} slot 0 grew instead of rotating"
    );
    let slot1 = logs.join(format!("{prefix}.1.jsonl"));
    let advanced = slot_text(&slot1);
    assert!(
        advanced.contains("\"count\":11"),
        "{prefix} did not advance onto slot 1: {advanced}"
    );
    assert_all_slots_within_cap(&logs);
    assert!(total_jsonl_bytes(&logs) <= u64::from(slots) * MAX_SLOT_BYTES as u64);

    seed_slot(&slot1, near);
    let epoch = read_pref_epoch(&pref_path(root)).unwrap();
    let (sink, producer) = DiagnosticsSink::start(
        root.to_path_buf(),
        FileWriterConfig { prefix, slots },
        may_create_logs,
        epoch,
    )
    .expect("restart");
    producer.try_emit_with_epoch(
        epoch,
        &DiagEvent {
            v: DiagEvent::SCHEMA_V,
            ts: "2026-01-01T00:00:22.000Z".into(),
            c: DiagComponent::Runner,
            ev: DiagEventName::RunTransition,
            fields: DiagFields {
                count: Some(22),
                ..Default::default()
            },
        },
    );
    thread::sleep(Duration::from_millis(500));
    drop(sink);
    let next = (1 + 1) % slots;
    let next_body = slot_text(&logs.join(format!("{prefix}.{next}.jsonl")));
    assert!(
        next_body.contains("\"count\":22"),
        "{prefix} restart did not advance to slot {next}: {next_body}"
    );
    assert_all_slots_within_cap(&logs);
    let names: Vec<_> = std::fs::read_dir(&logs)
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".jsonl"))
        .collect();
    assert!(
        names.len() <= slots as usize,
        "{prefix} extra slots: {names:?}"
    );
    assert!(
        names.iter().all(|name| name.starts_with(prefix)),
        "{prefix} unexpected names: {names:?}"
    );

    let epoch = read_pref_epoch(&pref_path(root)).unwrap();
    let (sink, producer) = DiagnosticsSink::start(
        root.to_path_buf(),
        FileWriterConfig { prefix, slots },
        may_create_logs,
        epoch,
    )
    .expect("interrupt");
    TEST_APPEND_STALL_MS.store(3_000, Ordering::SeqCst);
    TEST_APPEND_GATE_HELD.store(false, Ordering::SeqCst);
    producer.try_emit_with_epoch(
        epoch,
        &DiagEvent {
            v: DiagEvent::SCHEMA_V,
            ts: "2026-01-01T00:00:33.000Z".into(),
            c: DiagComponent::Runner,
            ev: DiagEventName::SinkDropped,
            fields: DiagFields {
                count: Some(424_242),
                ..Default::default()
            },
        },
    );
    assert!(wait_until(Duration::from_secs(5), || {
        TEST_APPEND_GATE_HELD.load(Ordering::SeqCst)
    }));
    drop(sink);
    TEST_APPEND_STALL_MS.store(0, Ordering::SeqCst);
    let interrupted = std::fs::read_dir(&logs)
        .unwrap()
        .flatten()
        .map(|entry| slot_text(&entry.path()))
        .collect::<String>();
    assert!(
        !interrupted.contains("424242"),
        "{prefix} interrupted append was written"
    );
    assert_all_slots_within_cap(&logs);
}

#[test]
fn t5_runner_and_desktop_rotate_across_restart_and_interrupted_append() {
    run_writer_rotation("runner", 4, true);
    run_writer_rotation("desktop", 2, false);
}

#[test]
fn pref_readback_mismatch_is_not_confirmed() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let original = stage_on(root);
    PREF_READBACK_MISMATCH.store(true, Ordering::SeqCst);
    let pref = pref_path(root);
    let epoch = read_pref_epoch(&pref).unwrap();
    let off = PrefRecord {
        state: PrefState::Off,
        writer: PrefWriter::Desktop,
        updated_utc_secs: epoch.updated_utc_secs + 1,
        generation: epoch.generation,
    };
    let intended = PrefRecord {
        state: PrefState::Off,
        writer: PrefWriter::Desktop,
        updated_utc_secs: epoch.updated_utc_secs + 1,
        generation: epoch.generation + 1,
    };
    let result = try_update_pref_once(&pref, off, epoch.updated_utc_secs + 1);
    assert!(
        matches!(result, ExclusiveUpdateResult::IoFailed),
        "exclusive update must not confirm, got {result:?}"
    );
    let stored_bytes = std::fs::read(&pref).unwrap();
    let stored = PrefRecord::decode(&stored_bytes).expect("stored record decodes");
    assert_eq!(stored_bytes.len(), stored.to_bytes().len());
    assert_eq!(stored, original);
    assert_ne!(stored, intended);
}
