//! Runner diagnostics bootstrap (O1.2a.2).

#![cfg(windows)]

use std::path::Path;

use apollo_client::diagnostics::pref_path;
use apollo_client::diagnostics::DiagnosticsProducer;
use apollo_client::profile::win::create_protected_directory;
use apollo_core::diagnostics::META_DIAG_PREF_CREATED;
use apollo_service::diagnostics::{emit_provider_failure, RunnerDiagnostics};
use apollo_service::runtime::SystemClock;
use apollo_service::store::{migrate, StateStore};
use rusqlite::Connection;
use std::sync::Arc;
use tempfile::TempDir;
use uuid::Uuid;

fn store_for(root: &Path) -> StateStore {
    create_protected_directory(root).expect("root");
    for sub in ["runtime", "evidence", "artifacts", "staging"] {
        create_protected_directory(&root.join(sub)).expect(sub);
    }
    let profile_id = Uuid::new_v4();
    let db_path = root.join("state.sqlite");
    let mut conn = Connection::open(&db_path).expect("sqlite");
    migrate(&mut conn, profile_id).expect("migrate");
    StateStore::new_with_root_and_clock(conn, profile_id, root.to_path_buf(), Arc::new(SystemClock))
}

#[test]
fn meta_marker_without_pref_creates_no_logs() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let store = store_for(root);
    store
        .with_connection(|conn| {
            conn.execute(
                "INSERT INTO meta (key, value) VALUES (?1, '1')",
                rusqlite::params![META_DIAG_PREF_CREATED],
            )?;
            Ok(())
        })
        .expect("meta");
    let diag = RunnerDiagnostics::initialize(root, &store);
    assert!(diag.producer().is_none());
    assert!(!pref_path(root).exists());
    assert!(!root.join("logs").exists());
}

#[test]
fn provider_timeout_emits_typed_jsonl_without_canary() {
    const CANARY: &str = "Bearer sk-synthetic-canary-token";
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let store = store_for(root);
    let diag = RunnerDiagnostics::initialize(root, &store);
    let producer = diag.producer().expect("producer");
    emit_provider_failure(&producer, "provider_timeout");
    std::thread::sleep(std::time::Duration::from_millis(600));
    drop(diag);
    let body = std::fs::read_to_string(root.join("logs").join("runner.0.jsonl")).expect("log");
    assert!(body.contains("provider_failure"));
    assert!(body.contains("provider_timeout"));
    assert!(!body.contains(CANARY));
    assert!(!body.contains("sk-synthetic"));
}
