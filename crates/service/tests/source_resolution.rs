#![cfg(windows)]

use std::path::PathBuf;
use std::process::Command;
use std::sync::Mutex;

use apollo_core::admission::{CallerContext, IdempotencyKey, SemanticSubmitPayload};
use apollo_core::sources::{
    sha256_hex, SourceResolutionError, MAX_SOURCE_BYTES, MEDIA_TYPE_MARKDOWN,
};
use apollo_core::wire::Submit;
use apollo_core::DB_SCHEMA_VERSION;
use apollo_service::bootstrap::start_service;
use apollo_service::sources::{
    read_retained_blob, resolve_and_pin_source, resolve_and_pin_source_with_hook, ResolutionHook,
};
use rusqlite::{params, Connection};
use tempfile::tempdir;
use uuid::Uuid;

fn create_test_run(
    svc: &apollo_service::bootstrap::RunningService,
    project_id: &str,
    source_ids: Vec<String>,
    key: &str,
) -> Uuid {
    let caller = CallerContext {
        profile_id: svc.profile_id,
        can_read_history: true,
    };
    let key = IdempotencyKey::parse(key).unwrap();
    let payload = SemanticSubmitPayload::from_submit(&Submit {
        project_id: project_id.to_string(),
        goal: "Compare docs".into(),
        source_ids,
    })
    .unwrap();
    let admission = svc.store.admit_task(caller, &key, &payload).unwrap();
    admission.run_id
}

#[tokio::test]
async fn v4_profile_migrates_to_v5_preserving_existing_records() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("v4-upgrade");

    // Bootstrap once to create a valid protected profile root and profile.json.
    let svc = start_service(&root).await.unwrap();
    let profile_id = svc.profile_id;
    svc.shutdown().await.unwrap();

    // Replace state.sqlite with a genuine v4 schema database containing existing records.
    let db_path = root.join("state.sqlite");
    let _ = std::fs::remove_file(&db_path);
    let _ = std::fs::remove_file(root.join("state.sqlite-wal"));
    let _ = std::fs::remove_file(root.join("state.sqlite-shm"));

    let task_id = Uuid::new_v4();
    let run_id = Uuid::new_v4();
    {
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "PRAGMA foreign_keys = ON;
             PRAGMA journal_mode = WAL;
             CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             CREATE TABLE fixture_projects (
                 profile_id TEXT NOT NULL,
                 project_id TEXT NOT NULL,
                 grant_active INTEGER NOT NULL CHECK (grant_active IN (0, 1)),
                 created_at TEXT NOT NULL,
                 updated_at TEXT NOT NULL,
                 PRIMARY KEY (profile_id, project_id)
             );
             CREATE TABLE fixture_sources (
                 profile_id TEXT NOT NULL,
                 project_id TEXT NOT NULL,
                 source_id TEXT NOT NULL,
                 source_path TEXT,
                 grant_active INTEGER NOT NULL CHECK (grant_active IN (0, 1)),
                 created_at TEXT NOT NULL,
                 updated_at TEXT NOT NULL,
                 PRIMARY KEY (profile_id, project_id, source_id),
                 FOREIGN KEY (profile_id, project_id) REFERENCES fixture_projects(profile_id, project_id)
             );
             CREATE TABLE tasks (
                 task_id TEXT PRIMARY KEY,
                 profile_id TEXT NOT NULL,
                 project_id TEXT NOT NULL,
                 goal TEXT NOT NULL,
                 source_ids_json TEXT NOT NULL,
                 created_at TEXT NOT NULL
             );
             CREATE TABLE runs (
                 run_id TEXT PRIMARY KEY,
                 task_id TEXT NOT NULL,
                 profile_id TEXT NOT NULL,
                 attempt_number INTEGER NOT NULL,
                 parent_run_id TEXT,
                 state TEXT NOT NULL,
                 cancel_requested INTEGER NOT NULL DEFAULT 0,
                 cursor_seq INTEGER NOT NULL,
                 min_retained_seq INTEGER NOT NULL,
                 created_at TEXT NOT NULL,
                 updated_at TEXT NOT NULL,
                 decision_json TEXT,
                 outcome_json TEXT
             );
             CREATE TABLE run_events (
                 run_id TEXT NOT NULL,
                 seq INTEGER NOT NULL,
                 event_type TEXT NOT NULL,
                 state TEXT NOT NULL,
                 occurred_at TEXT NOT NULL,
                 payload_json TEXT NOT NULL DEFAULT '{}',
                 PRIMARY KEY (run_id, seq)
             );
             CREATE TABLE idempotency_receipts (
                 profile_id TEXT NOT NULL,
                 command TEXT NOT NULL,
                 idempotency_key TEXT NOT NULL,
                 payload_version INTEGER NOT NULL,
                 semantic_payload_json TEXT NOT NULL,
                 task_id TEXT NOT NULL,
                 run_id TEXT NOT NULL,
                 created_at TEXT NOT NULL,
                 PRIMARY KEY (profile_id, command, idempotency_key)
             );
             CREATE TABLE run_journal (
                 run_id TEXT PRIMARY KEY,
                 phase TEXT NOT NULL,
                 target_id TEXT,
                 expected_sha256 TEXT,
                 checks_json TEXT NOT NULL DEFAULT '[]',
                 evidence_json TEXT NOT NULL DEFAULT '[]',
                 report_json TEXT,
                 updated_at TEXT NOT NULL
             );",
        )
        .unwrap();

        let p = profile_id.to_string();
        let now = "2026-12-15T01:00:00Z";
        conn.execute(
            "INSERT INTO meta (key, value) VALUES ('profile_id', ?1), ('db_schema_version', '4')",
            params![&p],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO fixture_projects VALUES (?1, 'legacy-proj', 1, ?2, ?2)",
            params![&p, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO fixture_sources VALUES (?1, 'legacy-proj', 'legacy-src', NULL, 1, ?2, ?2)",
            params![&p, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO tasks VALUES (?1, ?2, 'legacy-proj', 'Legacy goal', '[\"legacy-src\"]', ?3)",
            params![task_id.to_string(), &p, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO runs VALUES (?1, ?2, ?3, 1, NULL, 'cancelled', 1, 2, 1, ?4, ?4, NULL,
             '{\"state\":\"cancelled\",\"reason\":\"stop_requested\",\"checks\":[],\"report\":null,\"evidence\":[],\"reconciliation_required\":false}')",
            params![run_id.to_string(), task_id.to_string(), &p, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO run_events VALUES (?1, 1, 'admitted', 'queued', ?2, '{}'),
             (?1, 2, 'settled', 'cancelled', ?2, '{}')",
            params![run_id.to_string(), now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO idempotency_receipts VALUES (?1, 'submit', 'legacy.key:1', 1,
             '{\"version\":1,\"project_id\":\"legacy-proj\",\"goal\":\"Legacy goal\",\"source_ids\":[\"legacy-src\"]}',
             ?2, ?3, ?4)",
            params![&p, task_id.to_string(), run_id.to_string(), now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO run_journal VALUES (?1, 'none', NULL, NULL, '[]', '[]', NULL, ?2)",
            params![run_id.to_string(), now],
        )
        .unwrap();
    }

    // Reopen through normal service startup: must migrate v4 -> v5 and preserve all records.
    let upgraded = start_service(&root).await.unwrap();
    assert_eq!(upgraded.profile_id, profile_id);

    let (schema_ver, task_count, event_count): (String, i64, i64) = upgraded
        .store
        .with_connection(|conn| {
            let ver: String = conn.query_row(
                "SELECT value FROM meta WHERE key = 'db_schema_version'",
                [],
                |r| r.get(0),
            )?;
            let tasks: i64 = conn.query_row("SELECT COUNT(*) FROM tasks", [], |r| r.get(0))?;
            let events: i64 =
                conn.query_row("SELECT COUNT(*) FROM run_events", [], |r| r.get(0))?;
            Ok((ver, tasks, events))
        })
        .unwrap();
    assert_eq!(schema_ver, DB_SCHEMA_VERSION.to_string());
    assert_eq!(task_count, 1);
    assert_eq!(event_count, 2);

    let snap = upgraded
        .store
        .get_run_snapshot(
            CallerContext {
                profile_id,
                can_read_history: true,
            },
            run_id,
        )
        .unwrap();
    assert_eq!(snap.task_id, task_id);
    assert_eq!(snap.run_id, run_id);
    assert_eq!(snap.cursor_seq, 2);

    upgraded.shutdown().await.unwrap();
}

#[tokio::test]
async fn authorized_source_pins_immutable_bytes_surviving_source_change() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("data");
    let scope = dir.path().join("scope");
    std::fs::create_dir_all(&scope).unwrap();

    let doc_path = scope.join("policy-v1.md");
    let original_bytes = b"# Policy v1\n\nAll services require TLS.\n";
    std::fs::write(&doc_path, original_bytes).unwrap();

    let svc = start_service(&root).await.unwrap();
    svc.store
        .register_fixture_project_with_scope("policies", &scope)
        .unwrap();
    svc.store
        .register_fixture_source("policies", "policy-old", Some("policy-v1.md"))
        .unwrap();

    let run_id = create_test_run(&svc, "policies", vec!["policy-old".into()], "c31.pin:001");
    let resolved = resolve_and_pin_source(&svc.store, &root, run_id, "policies", "policy-old", 0)
        .expect("pin authorized markdown");

    assert_eq!(resolved.pinned.source_id, "policy-old");
    assert_eq!(resolved.pinned.bytes, original_bytes);
    assert_eq!(resolved.pinned.sha256, sha256_hex(original_bytes));
    assert_eq!(resolved.pinned.media_type, MEDIA_TYPE_MARKDOWN);
    assert!(resolved.pinned.file_identity.is_some());
    assert_eq!(resolved.record.ref_id, resolved.pinned.ref_id);

    // Mutate and then delete the original source file.
    std::fs::write(&doc_path, b"# Policy v1 MUTATED\n").unwrap();
    std::fs::remove_file(&doc_path).unwrap();

    // Pinned evidence record and retained bytes must remain intact and match original SHA-256.
    let stored = svc
        .store
        .get_run_evidence_record(run_id, resolved.record.ref_id)
        .unwrap();
    assert_eq!(stored.sha256, sha256_hex(original_bytes));
    let retained = read_retained_blob(&root, &stored.storage_rel_path).unwrap();
    assert_eq!(retained, original_bytes);
    assert_eq!(sha256_hex(&retained), stored.sha256);

    svc.shutdown().await.unwrap();
}

#[tokio::test]
async fn windows_path_escape_and_junction_escape_fail_closed() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("data");
    let scope = dir.path().join("scope");
    let outside = dir.path().join("outside");
    std::fs::create_dir_all(&scope).unwrap();
    std::fs::create_dir_all(&outside).unwrap();

    let secret_file = outside.join("secret.md");
    std::fs::write(&secret_file, b"# Outside Secret\n").unwrap();

    // Create a real Windows NTFS directory junction inside `scope` pointing to `outside`.
    let junction = scope.join("linked_dir");
    let mklink = Command::new("cmd")
        .args([
            "/C",
            "mklink",
            "/J",
            junction.to_str().unwrap(),
            outside.to_str().unwrap(),
        ])
        .output()
        .expect("run mklink /J");
    assert!(
        mklink.status.success(),
        "mklink /J failed: {}",
        String::from_utf8_lossy(&mklink.stderr)
    );

    let svc = start_service(&root).await.unwrap();
    svc.store
        .register_fixture_project_with_scope("policies", &scope)
        .unwrap();
    svc.store
        .register_fixture_source("policies", "escape-dotdot", Some(r"..\outside\secret.md"))
        .unwrap();
    svc.store
        .register_fixture_source(
            "policies",
            "escape-abs",
            Some(secret_file.to_str().unwrap()),
        )
        .unwrap();
    svc.store
        .register_fixture_source("policies", "escape-junction", Some(r"linked_dir\secret.md"))
        .unwrap();

    let run_id = create_test_run(
        &svc,
        "policies",
        vec!["escape-dotdot".into()],
        "c31.esc:001",
    );

    for src in ["escape-dotdot", "escape-abs", "escape-junction"] {
        let err = resolve_and_pin_source(&svc.store, &root, run_id, "policies", src, 0)
            .expect_err(&format!("{src} must be rejected"));
        assert!(
            matches!(err, SourceResolutionError::ScopeEscape(_)),
            "expected ScopeEscape for {src}, got {err:?}"
        );
    }

    assert!(svc.store.list_run_evidence(run_id).unwrap().is_empty());

    // Cleanup junction before tempdir drops.
    let _ = std::fs::remove_dir(&junction);
    svc.shutdown().await.unwrap();
}

struct ReplaceFileHook {
    target: PathBuf,
    replacement: PathBuf,
    fired: Mutex<bool>,
}

impl ResolutionHook for ReplaceFileHook {
    fn after_open(&self) {
        let mut guard = self.fired.lock().unwrap();
        if *guard {
            return;
        }
        *guard = true;
        // Move the original file out of the way and move a distinct file into its path,
        // giving the registered path a brand-new NTFS file index while the old handle is open.
        let backup = self.target.with_extension("old");
        std::fs::rename(&self.target, &backup).expect("rename original aside");
        std::fs::rename(&self.replacement, &self.target).expect("swap in replacement");
    }
}

#[tokio::test]
async fn windows_file_replacement_during_resolution_fails_closed() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("data");
    let scope = dir.path().join("scope");
    std::fs::create_dir_all(&scope).unwrap();

    let target = scope.join("live.md");
    let replacement = scope.join("swap.md");
    std::fs::write(&target, b"# Original Revision\n").unwrap();
    std::fs::write(&replacement, b"# Swapped Revision\n").unwrap();

    let svc = start_service(&root).await.unwrap();
    svc.store
        .register_fixture_project_with_scope("policies", &scope)
        .unwrap();
    svc.store
        .register_fixture_source("policies", "live-doc", Some("live.md"))
        .unwrap();

    let run_id = create_test_run(&svc, "policies", vec!["live-doc".into()], "c31.rep:001");
    let hook = ReplaceFileHook {
        target: target.clone(),
        replacement: replacement.clone(),
        fired: Mutex::new(false),
    };

    let err = resolve_and_pin_source_with_hook(
        &svc.store, &root, run_id, "policies", "live-doc", 0, &hook,
    )
    .expect_err("file replacement during resolution must fail closed");

    assert!(
        matches!(err, SourceResolutionError::SourceReplaced(_)),
        "expected SourceReplaced, got {err:?}"
    );
    assert!(svc.store.list_run_evidence(run_id).unwrap().is_empty());
    let run_ev_dir = root.join("evidence").join(run_id.to_string());
    if run_ev_dir.exists() {
        assert_eq!(std::fs::read_dir(&run_ev_dir).unwrap().count(), 0);
    }

    svc.shutdown().await.unwrap();
}

#[tokio::test]
async fn cross_project_source_denial_and_unscoped_project_fail_closed() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("data");
    let scope_a = dir.path().join("scope-a");
    let scope_b = dir.path().join("scope-b");
    std::fs::create_dir_all(&scope_a).unwrap();
    std::fs::create_dir_all(&scope_b).unwrap();
    std::fs::write(scope_a.join("a.md"), b"# A\n").unwrap();
    std::fs::write(scope_b.join("b.md"), b"# B\n").unwrap();

    let svc = start_service(&root).await.unwrap();
    svc.store
        .register_fixture_project_with_scope("proj-a", &scope_a)
        .unwrap();
    svc.store
        .register_fixture_source("proj-a", "src-a", Some("a.md"))
        .unwrap();
    svc.store
        .register_fixture_project_with_scope("proj-b", &scope_b)
        .unwrap();
    svc.store
        .register_fixture_source("proj-b", "src-b", Some("b.md"))
        .unwrap();
    // Unscoped project
    svc.store.register_fixture_project("unscoped").unwrap();
    svc.store
        .register_fixture_source("unscoped", "src-u", Some("a.md"))
        .unwrap();

    let run_a = create_test_run(&svc, "proj-a", vec!["src-a".into()], "c31.cross:001");
    let err = resolve_and_pin_source(&svc.store, &root, run_a, "proj-a", "src-b", 0)
        .expect_err("cross-project source must be denied");
    assert!(
        matches!(err, SourceResolutionError::CrossProjectDenied(_)),
        "expected CrossProjectDenied, got {err:?}"
    );

    let run_u = create_test_run(&svc, "unscoped", vec!["src-u".into()], "c31.unscoped:001");
    let err_u = resolve_and_pin_source(&svc.store, &root, run_u, "unscoped", "src-u", 0)
        .expect_err("unscoped project must fail closed");
    assert!(
        matches!(err_u, SourceResolutionError::ScopeEscape(_)),
        "expected ScopeEscape for unscoped project, got {err_u:?}"
    );

    svc.shutdown().await.unwrap();
}

struct RevokeAfterReadHook {
    store: apollo_service::store::StateStore,
    project_id: String,
    source_id: Option<String>,
}

impl ResolutionHook for RevokeAfterReadHook {
    fn after_read(&self) {
        if let Some(src) = &self.source_id {
            self.store
                .revoke_fixture_source(&self.project_id, src)
                .unwrap();
        } else {
            self.store.revoke_fixture_project(&self.project_id).unwrap();
        }
    }
}

#[tokio::test]
async fn live_grant_revocation_during_resolution_fails_closed() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("data");
    let scope = dir.path().join("scope");
    std::fs::create_dir_all(&scope).unwrap();
    std::fs::write(scope.join("doc1.md"), b"# Doc 1\n").unwrap();
    std::fs::write(scope.join("doc2.md"), b"# Doc 2\n").unwrap();

    let svc = start_service(&root).await.unwrap();
    svc.store
        .register_fixture_project_with_scope("policies", &scope)
        .unwrap();
    svc.store
        .register_fixture_source("policies", "doc1", Some("doc1.md"))
        .unwrap();
    svc.store
        .register_fixture_source("policies", "doc2", Some("doc2.md"))
        .unwrap();

    let run_id = create_test_run(
        &svc,
        "policies",
        vec!["doc1".into(), "doc2".into()],
        "c31.rev:001",
    );

    // Case 1: Source grant revoked mid-resolution (after read, before DB pin commit).
    let hook_src = RevokeAfterReadHook {
        store: svc.store.clone(),
        project_id: "policies".into(),
        source_id: Some("doc1".into()),
    };
    let err1 = resolve_and_pin_source_with_hook(
        &svc.store, &root, run_id, "policies", "doc1", 0, &hook_src,
    )
    .expect_err("source grant revocation mid-resolution must fail closed");
    assert!(
        matches!(err1, SourceResolutionError::GrantRevoked(_)),
        "expected GrantRevoked, got {err1:?}"
    );

    // Case 2: Project grant revoked mid-resolution.
    let hook_proj = RevokeAfterReadHook {
        store: svc.store.clone(),
        project_id: "policies".into(),
        source_id: None,
    };
    let err2 = resolve_and_pin_source_with_hook(
        &svc.store, &root, run_id, "policies", "doc2", 1, &hook_proj,
    )
    .expect_err("project grant revocation mid-resolution must fail closed");
    assert!(
        matches!(err2, SourceResolutionError::GrantRevoked(_)),
        "expected GrantRevoked, got {err2:?}"
    );

    // Neither pin persisted and no orphaned evidence blobs remain on disk.
    assert!(svc.store.list_run_evidence(run_id).unwrap().is_empty());
    let run_ev_dir = root.join("evidence").join(run_id.to_string());
    if run_ev_dir.exists() {
        assert_eq!(std::fs::read_dir(&run_ev_dir).unwrap().count(), 0);
    }

    svc.shutdown().await.unwrap();
}

#[tokio::test]
async fn bounded_markdown_input_validation_fails_closed() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("data");
    let scope = dir.path().join("scope");
    std::fs::create_dir_all(&scope).unwrap();

    std::fs::write(scope.join("empty.md"), b"").unwrap();
    std::fs::write(scope.join("oversized.md"), vec![b'x'; MAX_SOURCE_BYTES + 1]).unwrap();
    std::fs::write(scope.join("badutf8.md"), [0xffu8, 0xfe, 0xfd]).unwrap();
    std::fs::write(scope.join("nul.md"), b"# Title\0body\n").unwrap();
    std::fs::write(scope.join("notes.txt"), b"plain text").unwrap();

    let svc = start_service(&root).await.unwrap();
    svc.store
        .register_fixture_project_with_scope("policies", &scope)
        .unwrap();
    for (id, file) in [
        ("empty", "empty.md"),
        ("oversized", "oversized.md"),
        ("badutf8", "badutf8.md"),
        ("nul", "nul.md"),
        ("txt", "notes.txt"),
    ] {
        svc.store
            .register_fixture_source("policies", id, Some(file))
            .unwrap();
    }

    let run_id = create_test_run(&svc, "policies", vec!["empty".into()], "c31.bounds:001");
    for id in ["empty", "oversized", "badutf8", "nul", "txt"] {
        let err = resolve_and_pin_source(&svc.store, &root, run_id, "policies", id, 0)
            .expect_err(&format!("{id} must fail input validation"));
        assert!(
            matches!(err, SourceResolutionError::InvalidInput(_)),
            "expected InvalidInput for {id}, got {err:?}"
        );
    }
    assert!(svc.store.list_run_evidence(run_id).unwrap().is_empty());

    svc.shutdown().await.unwrap();
}
