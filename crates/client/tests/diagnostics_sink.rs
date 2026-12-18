//! Diagnostics sink integration (O1.2a.2).

#![cfg(windows)]

use std::path::Path;
use std::thread;
use std::time::Duration;

use apollo_client::diagnostics::{
    create_new_pref, open_validated_logs_dir, pref_path, read_pref_epoch, DiagnosticsSink,
    FileWriterConfig,
};
use apollo_client::profile::win::create_protected_directory;
use apollo_core::diagnostics::{DiagComponent, DiagEvent, DiagEventName, DiagFields, PrefRecord};
use tempfile::TempDir;

fn stage(root: &Path) {
    create_protected_directory(root).expect("root");
    create_protected_directory(&root.join("logs")).expect("logs");
    let bytes = PrefRecord::encode_on_runner_init(1);
    create_new_pref(&pref_path(root), &bytes).expect("pref");
}

#[test]
fn sink_stays_alive_beyond_shutdown_drain_window() {
    let dir = TempDir::new().unwrap();
    stage(dir.path());
    let epoch = read_pref_epoch(&pref_path(dir.path())).unwrap();
    let logs = open_validated_logs_dir(dir.path()).unwrap();
    let sink = DiagnosticsSink::start(
        dir.path().to_path_buf(),
        logs,
        FileWriterConfig {
            prefix: "runner",
            slots: 4,
        },
    )
    .expect("sink");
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
    sink.try_emit(epoch, &event);
    thread::sleep(Duration::from_millis(100));
    let log_file = dir.path().join("logs").join("runner.0.jsonl");
    let body = std::fs::read_to_string(log_file).expect("log");
    assert!(body.contains("sink_dropped"));
}
