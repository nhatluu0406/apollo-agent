#![cfg(windows)]

//! Desktop JSONL redaction with synthetic sensitive input in the process environment.

use std::thread;
use std::time::Duration;

use apollo_client::diagnostics::{
    create_new_pref, pref_path, read_pref_epoch, DiagnosticsSink, FileWriterConfig,
};
use apollo_client::profile::win::create_protected_directory;
use apollo_core::diagnostics::{DiagComponent, DiagEvent, DiagEventName, DiagFields, PrefRecord};
use tempfile::TempDir;

const CANARY: &str = "sk-synthetic-canary-token";

#[test]
fn desktop_jsonl_redacts_sensitive_process_env_fixture() {
    std::env::set_var("APOLLO_DESKTOP_REDACTION_CANARY", CANARY);
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    create_protected_directory(root).expect("root");
    create_protected_directory(&root.join("logs")).expect("logs");
    let on = PrefRecord::encode_on_runner_init(1);
    create_new_pref(&pref_path(root), &on).expect("pref");
    let epoch = read_pref_epoch(&pref_path(root)).unwrap();
    let (sink, producer) = DiagnosticsSink::start(
        root.to_path_buf(),
        FileWriterConfig {
            prefix: "desktop",
            slots: 2,
        },
        false,
        epoch,
    )
    .expect("sink");
    producer.try_emit_with_epoch(
        epoch,
        &DiagEvent {
            v: DiagEvent::SCHEMA_V,
            ts: "2026-01-01T00:00:00.000Z".into(),
            c: DiagComponent::Desktop,
            ev: DiagEventName::ProviderFailure,
            fields: DiagFields {
                code: Some("provider_timeout"),
                ..Default::default()
            },
        },
    );
    thread::sleep(Duration::from_millis(500));
    drop(sink);
    let log = root.join("logs").join("desktop.0.jsonl");
    let body = std::fs::read_to_string(&log).expect("desktop log");
    assert!(body.contains("provider_failure"));
    assert!(body.contains("provider_timeout"));
    assert!(!body.contains(CANARY));
    assert!(!body.contains("sk-synthetic"));
}
