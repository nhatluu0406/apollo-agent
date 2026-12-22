//! Diagnostics sink integration (O1.2a.2).

#![cfg(windows)]

use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::RwLock;
use std::thread;
use std::time::{Duration, Instant};

use apollo_client::diagnostics::{
    create_new_pref, pref_path, read_pref_epoch, DiagnosticsSink, FileWriterConfig,
    TEST_APPEND_STALL_MS,
};
use apollo_client::profile::win::create_protected_directory;
use apollo_core::diagnostics::{DiagComponent, DiagEvent, DiagEventName, DiagFields, PrefRecord};
use tempfile::TempDir;

const WRITE_WAIT_TIMEOUT: Duration = Duration::from_secs(5);
const POLL_INTERVAL: Duration = Duration::from_millis(10);

static APPEND_STALL_LOCK: RwLock<()> = RwLock::new(());

struct AppendStallGuard;

impl AppendStallGuard {
    fn new(ms: u32) -> Self {
        TEST_APPEND_STALL_MS.store(ms, Ordering::SeqCst);
        Self
    }
}

impl Drop for AppendStallGuard {
    fn drop(&mut self) {
        TEST_APPEND_STALL_MS.store(0, Ordering::SeqCst);
    }
}

fn encoded_len(event: &DiagEvent) -> u64 {
    event.encode_line().expect("encode").len() as u64
}

fn wait_for_log_bytes(path: &Path, min_bytes: u64, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    loop {
        let last_state = match std::fs::metadata(path) {
            Ok(meta) if meta.len() >= min_bytes => return,
            Ok(meta) => format!("len={} (< {min_bytes})", meta.len()),
            Err(err) => format!("err={:?}", err.kind()),
        };
        if Instant::now() >= deadline {
            panic!(
                "timed out after {:?} waiting for {} to reach >= {} bytes ({})",
                timeout,
                path.display(),
                min_bytes,
                last_state
            );
        }
        thread::sleep(POLL_INTERVAL);
    }
}

fn stage(root: &Path) {
    create_protected_directory(root).expect("root");
    create_protected_directory(&root.join("logs")).expect("logs");
    let bytes = PrefRecord::encode_on_runner_init(1);
    create_new_pref(&pref_path(root), &bytes).expect("pref");
}

fn start_runner_sink(
    root: &Path,
) -> (
    apollo_client::diagnostics::DiagnosticsSink,
    apollo_client::diagnostics::DiagnosticsProducer,
) {
    let epoch = read_pref_epoch(&pref_path(root)).expect("epoch");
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
    (sink, producer)
}

#[test]
fn sink_stays_alive_beyond_shutdown_drain_window() {
    let _stall_read = APPEND_STALL_LOCK.read().unwrap_or_else(|e| e.into_inner());
    let dir = TempDir::new().unwrap();
    stage(dir.path());
    let epoch = read_pref_epoch(&pref_path(dir.path())).unwrap();
    let (mut sink, producer) = start_runner_sink(dir.path());
    thread::sleep(Duration::from_millis(600));
    let event = DiagEvent {
        v: DiagEvent::SCHEMA_V,
        ts: "2026-01-01T00:00:00.000Z".into(),
        c: DiagComponent::Runner,
        ev: DiagEventName::SinkDropped,
        fields: DiagFields {
            count: Some(1),
            ..Default::default()
        },
    };
    let log_file = dir.path().join("logs").join("runner.0.jsonl");
    producer.try_emit_with_epoch(epoch, &event);
    wait_for_log_bytes(&log_file, encoded_len(&event), WRITE_WAIT_TIMEOUT);
    sink.shutdown();
    let body = std::fs::read_to_string(log_file).expect("log");
    assert!(body.contains("sink_dropped"));
}

#[test]
fn sink_waits_for_slow_append_after_idle_window() {
    let _stall_write = APPEND_STALL_LOCK.write().unwrap_or_else(|e| e.into_inner());
    let _stall = AppendStallGuard::new(250);
    let dir = TempDir::new().unwrap();
    stage(dir.path());
    let epoch = read_pref_epoch(&pref_path(dir.path())).unwrap();
    let (mut sink, producer) = start_runner_sink(dir.path());
    thread::sleep(Duration::from_millis(600));
    let event = DiagEvent {
        v: DiagEvent::SCHEMA_V,
        ts: "2026-01-01T00:00:00.500Z".into(),
        c: DiagComponent::Runner,
        ev: DiagEventName::SinkDropped,
        fields: DiagFields {
            count: Some(2),
            ..Default::default()
        },
    };
    let log_file = dir.path().join("logs").join("runner.0.jsonl");
    producer.try_emit_with_epoch(epoch, &event);
    wait_for_log_bytes(&log_file, encoded_len(&event), WRITE_WAIT_TIMEOUT);
    sink.shutdown();
    let body = std::fs::read_to_string(log_file).expect("log");
    assert!(body.contains("sink_dropped"));
}

#[test]
fn producer_clone_held_does_not_block_sink_shutdown_join() {
    let _stall_read = APPEND_STALL_LOCK.read().unwrap_or_else(|e| e.into_inner());
    let dir = TempDir::new().unwrap();
    stage(dir.path());
    let (sink, producer) = start_runner_sink(dir.path());
    let _hold = producer.clone();
    let start = Instant::now();
    drop(sink);
    assert!(
        start.elapsed() < Duration::from_secs(3),
        "sink shutdown did not join promptly"
    );
}

#[test]
fn queued_stale_epoch_dropped_without_rewrite() {
    let _stall_read = APPEND_STALL_LOCK.read().unwrap_or_else(|e| e.into_inner());
    let dir = TempDir::new().unwrap();
    stage(dir.path());
    let epoch_v1 = read_pref_epoch(&pref_path(dir.path())).unwrap();
    let (mut sink, producer) = start_runner_sink(dir.path());
    let stale = DiagEvent {
        v: DiagEvent::SCHEMA_V,
        ts: "2026-01-01T00:00:01.000Z".into(),
        c: DiagComponent::Runner,
        ev: DiagEventName::SinkDropped,
        fields: DiagFields {
            count: Some(99),
            ..Default::default()
        },
    };
    producer.try_emit_with_epoch(epoch_v1, &stale);
    let bump = apollo_core::diagnostics::PrefRecord {
        state: apollo_core::diagnostics::PrefState::On,
        writer: apollo_core::diagnostics::PrefWriter::Desktop,
        updated_utc_secs: epoch_v1.updated_utc_secs + 10,
        generation: epoch_v1.generation + 1,
    };
    use apollo_client::diagnostics::{try_update_pref_once, ExclusiveUpdateResult};
    assert!(matches!(
        try_update_pref_once(&pref_path(dir.path()), bump, bump.updated_utc_secs),
        ExclusiveUpdateResult::Confirmed(_)
    ));
    let epoch_v2 = read_pref_epoch(&pref_path(dir.path())).unwrap();
    let fresh = DiagEvent {
        v: DiagEvent::SCHEMA_V,
        ts: "2026-01-01T00:00:02.000Z".into(),
        c: DiagComponent::Runner,
        ev: DiagEventName::RunnerStart,
        fields: DiagFields::default(),
    };
    let log_file = dir.path().join("logs").join("runner.0.jsonl");
    producer.try_emit_with_epoch(epoch_v2, &fresh);
    wait_for_log_bytes(&log_file, encoded_len(&fresh), WRITE_WAIT_TIMEOUT);
    sink.shutdown();
    let body = std::fs::read_to_string(log_file).expect("log");
    assert!(body.contains("runner_start"));
    assert!(!body.contains("sink_dropped"));
}

#[test]
fn same_process_reenable_after_off_without_backfill() {
    use apollo_client::diagnostics::{
        try_update_pref_once, update_pref_exclusive, ExclusiveUpdateResult,
    };
    use apollo_core::diagnostics::{PrefRecord, PrefState, PrefWriter};

    let _stall_read = APPEND_STALL_LOCK.read().unwrap_or_else(|e| e.into_inner());
    let dir = TempDir::new().unwrap();
    stage(dir.path());
    let epoch_on = read_pref_epoch(&pref_path(dir.path())).unwrap();
    let (mut sink, producer) = start_runner_sink(dir.path());
    let log_file = dir.path().join("logs").join("runner.0.jsonl");
    let on_a = DiagEvent {
        v: DiagEvent::SCHEMA_V,
        ts: "2026-01-01T00:00:10.000Z".into(),
        c: DiagComponent::Runner,
        ev: DiagEventName::RunnerStart,
        fields: DiagFields::default(),
    };
    let on_a_len = encoded_len(&on_a);
    producer.try_emit_with_epoch(epoch_on, &on_a);
    wait_for_log_bytes(&log_file, on_a_len, WRITE_WAIT_TIMEOUT);

    let off = PrefRecord {
        state: PrefState::Off,
        writer: PrefWriter::Desktop,
        updated_utc_secs: epoch_on.updated_utc_secs + 1,
        generation: epoch_on.generation,
    };
    // The bytes can become visible before the writer releases its preference read gate.
    assert!(matches!(
        update_pref_exclusive(&pref_path(dir.path()), off, off.updated_utc_secs),
        ExclusiveUpdateResult::Confirmed(_)
    ));
    thread::sleep(Duration::from_millis(250));
    let while_off = DiagEvent {
        v: DiagEvent::SCHEMA_V,
        ts: "2026-01-01T00:00:11.000Z".into(),
        c: DiagComponent::Runner,
        ev: DiagEventName::SinkDropped,
        fields: DiagFields {
            count: Some(77),
            ..Default::default()
        },
    };
    producer.try_emit(&while_off);
    thread::sleep(Duration::from_millis(200));

    let on_again = PrefRecord {
        state: PrefState::On,
        writer: PrefWriter::Desktop,
        updated_utc_secs: off.updated_utc_secs + 1,
        generation: epoch_on.generation + 1,
    };
    assert!(matches!(
        try_update_pref_once(&pref_path(dir.path()), on_again, on_again.updated_utc_secs),
        ExclusiveUpdateResult::Confirmed(_)
    ));
    thread::sleep(Duration::from_millis(250));
    let on_b = DiagEvent {
        v: DiagEvent::SCHEMA_V,
        ts: "2026-01-01T00:00:12.000Z".into(),
        c: DiagComponent::Runner,
        ev: DiagEventName::RunnerStart,
        fields: DiagFields {
            build: Some("reenable"),
            ..Default::default()
        },
    };
    let on_b_len = encoded_len(&on_b);
    producer.try_emit(&on_b);
    wait_for_log_bytes(&log_file, on_a_len + on_b_len, WRITE_WAIT_TIMEOUT);
    sink.shutdown();
    let body = std::fs::read_to_string(log_file).expect("log");
    assert!(body.contains("runner_start"));
    assert!(!body.contains("sink_dropped"));
    assert!(body.matches("runner_start").count() >= 2);
}
