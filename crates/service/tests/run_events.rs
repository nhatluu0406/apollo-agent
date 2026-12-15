use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use apollo_client::{ApiClient, WatchItem};
use apollo_core::admission::CallerContext;
use apollo_core::runs::{EventKind, RunError};
use apollo_core::wire::{
    ArtifactRef, Check, DecisionPrompt, EvidenceRef, Outcome, RunState, Submit,
    TerminalOutcomeState,
};
use apollo_service::api::FixtureHooks;
use apollo_service::bootstrap::{
    start_service, start_service_with_metrics, ListenerMetrics, RunningService,
};
use rusqlite::{params, Connection};
use tempfile::TempDir;
use uuid::Uuid;

fn test_profile_dir(name: &str) -> (TempDir, std::path::PathBuf) {
    let dir = tempfile::Builder::new()
        .prefix(&format!("apollo-c22-{name}-"))
        .tempdir()
        .expect("create temp parent");
    let root = dir.path().join("data");
    (dir, root)
}

async fn shutdown_with_deadline(service: RunningService) {
    tokio::time::timeout(Duration::from_secs(10), service.shutdown())
        .await
        .expect("service shutdown timed out")
        .expect("service shutdown failed");
}

fn sample_submit() -> Submit {
    Submit {
        project_id: "policies".into(),
        goal: "Compare policy revisions.".into(),
        source_ids: vec!["policy-old".into(), "policy-new".into()],
    }
}

fn sample_succeeded_outcome() -> Outcome {
    let ev_ref = EvidenceRef {
        ref_id: Uuid::new_v4(),
        sha256: Some("a".repeat(64)),
        kind: Some("source_snapshot".into()),
    };
    Outcome {
        state: TerminalOutcomeState::Succeeded,
        reason: None,
        checks: vec![Check {
            code: "citation_resolves".into(),
            status: "passed".into(),
            evidence: vec![ev_ref.clone()],
            extra: Default::default(),
        }],
        report: Some(ArtifactRef {
            ref_id: Uuid::new_v4(),
            sha256: Some("b".repeat(64)),
            kind: Some("report".into()),
        }),
        evidence: vec![ev_ref],
        reconciliation_required: false,
        extra: Default::default(),
    }
}

fn sample_failed_outcome(reason: &str) -> Outcome {
    Outcome {
        state: TerminalOutcomeState::Failed,
        reason: Some(reason.into()),
        checks: vec![],
        report: None,
        evidence: vec![],
        reconciliation_required: false,
        extra: Default::default(),
    }
}

#[tokio::test]
async fn snapshot_and_watch_capture_write_between_snapshot_and_watch_through_terminal_drain() {
    let (_tmp, root) = test_profile_dir("snap-watch-drain");
    let svc = start_service(&root).await.expect("start service");
    svc.store.register_fixture_project("policies").unwrap();
    svc.store
        .register_fixture_source("policies", "policy-old", None)
        .unwrap();
    svc.store
        .register_fixture_source("policies", "policy-new", None)
        .unwrap();

    let client = ApiClient::connect(&root).await.expect("connect client");
    let caps = client
        .capabilities(client.negotiated_version())
        .await
        .expect("capabilities");
    assert_eq!(caps.data.features.get("runs"), Some(&true));
    assert_eq!(caps.data.features.get("watch"), Some(&true));

    let admission = client
        .submit_task("c22.snap.001", &sample_submit())
        .await
        .expect("submit");
    let run_id = admission.data.run_id;

    // Take snapshot at cursor_seq = 1 (queued).
    let snap = client.get_run(run_id).await.expect("get_run").data;
    assert_eq!(snap.run_id, run_id);
    assert_eq!(snap.task_id, admission.data.task_id);
    assert_eq!(snap.attempt_number, 1);
    assert_eq!(snap.state, RunState::Queued);
    assert_eq!(snap.cursor_seq, 1);
    assert_eq!(snap.min_retained_seq, 1);
    assert!(snap.outcome.is_none());

    // Write seq 2 AFTER snapshot and BEFORE watch opens.
    let (snap2, ev2) = svc
        .store
        .transition_run(
            run_id,
            RunState::Running,
            EventKind::StateChanged,
            None,
            None,
        )
        .expect("transition queued -> running");
    assert_eq!(snap2.cursor_seq, 2);
    assert_eq!(ev2.seq, 2);

    // Open watcher from the prior snapshot's cursor (after = 1).
    let mut watcher = client.watch_from_snapshot(&snap);

    // First item must be seq 2 (written between snapshot and watch).
    let item2 = tokio::time::timeout(Duration::from_secs(5), watcher.next_item())
        .await
        .expect("timeout waiting for seq 2")
        .expect("watch error")
        .expect("expected seq 2");
    match item2 {
        WatchItem::Event(ev) => {
            assert_eq!(ev.seq, 2);
            assert_eq!(ev.state, RunState::Running);
            assert_eq!(ev.event_type, "state_changed");
        }
        other => panic!("expected Event(2), got {other:?}"),
    }

    // Emit seq 3 (verifying) and seq 4 (succeeded) while stream is open.
    svc.store
        .transition_run(
            run_id,
            RunState::Verifying,
            EventKind::StateChanged,
            None,
            None,
        )
        .expect("running -> verifying");
    svc.store
        .transition_run(
            run_id,
            RunState::Succeeded,
            EventKind::Settled,
            None,
            Some(sample_succeeded_outcome()),
        )
        .expect("verifying -> succeeded");

    let mut seen = Vec::new();
    while let Some(item) = tokio::time::timeout(Duration::from_secs(5), watcher.next_item())
        .await
        .expect("watch drain timeout")
        .expect("watch drain error")
    {
        match item {
            WatchItem::Event(ev) => seen.push((ev.seq, ev.event_type, ev.state)),
            WatchItem::SnapshotRefreshed(s) => panic!("unexpected snapshot refresh: {s:?}"),
        }
    }
    assert_eq!(
        seen,
        vec![
            (3, "state_changed".to_string(), RunState::Verifying),
            (4, "settled".to_string(), RunState::Succeeded),
        ]
    );
    assert!(watcher.is_terminal());
    assert_eq!(watcher.last_applied_seq(), 4);

    // wait_for_run on an already-terminal run returns the terminal snapshot immediately.
    let final_snap = client.wait_for_run(run_id).await.expect("wait_for_run");
    assert_eq!(final_snap.state, RunState::Succeeded);
    assert_eq!(final_snap.cursor_seq, 4);
    assert!(final_snap.outcome.as_ref().unwrap().report.is_some());

    shutdown_with_deadline(svc).await;
}

#[tokio::test]
async fn rollback_and_cursor_consistency_keep_state_and_events_atomic() {
    let (_tmp, root) = test_profile_dir("rollback-cursor");
    let svc = start_service(&root).await.expect("start service");
    svc.store.register_fixture_project("policies").unwrap();
    svc.store
        .register_fixture_source("policies", "policy-old", None)
        .unwrap();

    let client = ApiClient::connect(&root).await.expect("connect");
    let submit = Submit {
        project_id: "policies".into(),
        goal: "Check rollback.".into(),
        source_ids: vec!["policy-old".into()],
    };
    let run_id = client
        .submit_task("c22.rollback.001", &submit)
        .await
        .expect("submit")
        .data
        .run_id;

    // Invalid transition: queued -> succeeded must fail closed and leave DB unchanged.
    let err = svc
        .store
        .transition_run(
            run_id,
            RunState::Succeeded,
            EventKind::Settled,
            None,
            Some(sample_succeeded_outcome()),
        )
        .expect_err("queued -> succeeded must fail");
    assert!(matches!(err, RunError::InvalidRequest(_)));

    // Invalid transition: queued -> failed without outcome must fail closed.
    let err2 = svc
        .store
        .transition_run(run_id, RunState::Failed, EventKind::Settled, None, None)
        .expect_err("terminal without outcome must fail");
    assert!(matches!(err2, RunError::InvalidRequest(_)));

    // Snapshot and durable events remain consistent at seq 1.
    let caller = CallerContext {
        profile_id: svc.profile_id,
        can_read_history: true,
    };
    let snap = svc
        .store
        .get_run_snapshot(caller, run_id)
        .expect("snapshot");
    let batch = svc
        .store
        .read_events_after(caller, run_id, 0)
        .expect("events");
    assert_eq!(snap.state, RunState::Queued);
    assert_eq!(snap.cursor_seq, 1);
    assert_eq!(batch.events.len(), 1);
    assert_eq!(batch.events[0].seq, snap.cursor_seq);

    // Valid transition queued -> running -> waiting_for_input (requires decision).
    svc.store
        .transition_run(
            run_id,
            RunState::Running,
            EventKind::StateChanged,
            None,
            None,
        )
        .expect("queued -> running");
    assert!(svc
        .store
        .transition_run(
            run_id,
            RunState::WaitingForInput,
            EventKind::DecisionRequested,
            None,
            None
        )
        .is_err());

    let decision = DecisionPrompt {
        decision_id: Uuid::new_v4(),
        run_id,
        kind: "select_source".into(),
        option_ids: vec!["policy-new".into()],
        expires_at: "2026-12-16T00:00:00Z".into(),
    };
    let (wait_snap, wait_ev) = svc
        .store
        .transition_run(
            run_id,
            RunState::WaitingForInput,
            EventKind::DecisionRequested,
            Some(decision.clone()),
            None,
        )
        .expect("running -> waiting_for_input");
    assert_eq!(wait_snap.cursor_seq, 3);
    assert_eq!(wait_ev.seq, 3);
    assert_eq!(wait_snap.decision, Some(decision));

    // wait_for_run returns waiting_for_input snapshot cleanly.
    let waited = client.wait_for_run(run_id).await.expect("wait_for_run");
    assert_eq!(waited.state, RunState::WaitingForInput);
    assert_eq!(waited.cursor_seq, 3);
    assert!(waited.decision.is_some());

    shutdown_with_deadline(svc).await;
}

#[tokio::test]
async fn reconnect_replays_strictly_ordered_events_without_duplicates() {
    let (_tmp, root) = test_profile_dir("reconnect-replay");
    let disconnect_after = Arc::new(AtomicI64::new(2));
    let svc = start_service_with_metrics(
        &root,
        ListenerMetrics {
            fixture_hooks: FixtureHooks {
                watch_disconnect_after_seq: Some(Arc::clone(&disconnect_after)),
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .await
    .expect("start service");
    svc.store.register_fixture_project("policies").unwrap();
    svc.store
        .register_fixture_source("policies", "policy-old", None)
        .unwrap();
    svc.store
        .register_fixture_source("policies", "policy-new", None)
        .unwrap();

    let client = ApiClient::connect(&root).await.expect("connect");
    let run_id = client
        .submit_task("c22.reconnect.001", &sample_submit())
        .await
        .expect("submit")
        .data
        .run_id;

    // Commit seq 2, 3, 4 before watch opens; server will forcibly close the stream right after seq 2.
    svc.store
        .transition_run(
            run_id,
            RunState::Running,
            EventKind::StateChanged,
            None,
            None,
        )
        .unwrap();
    svc.store
        .transition_run(
            run_id,
            RunState::Verifying,
            EventKind::StateChanged,
            None,
            None,
        )
        .unwrap();
    svc.store
        .transition_run(
            run_id,
            RunState::Succeeded,
            EventKind::Settled,
            None,
            Some(sample_succeeded_outcome()),
        )
        .unwrap();

    let mut watcher = client.watch_run(run_id, Some(0));
    let mut seqs = Vec::new();
    while let Some(item) = tokio::time::timeout(Duration::from_secs(5), watcher.next_item())
        .await
        .expect("reconnect watch timeout")
        .expect("reconnect watch error")
    {
        match item {
            WatchItem::Event(ev) => seqs.push(ev.seq),
            WatchItem::SnapshotRefreshed(s) => panic!("unexpected refresh: {s:?}"),
        }
    }
    // Hook fired (reset to 0) and watcher resumed from seq 2 without duplicating 1 or 2.
    assert_eq!(disconnect_after.load(Ordering::SeqCst), 0);
    assert_eq!(seqs, vec![1, 2, 3, 4]);
    assert!(watcher.is_terminal());

    shutdown_with_deadline(svc).await;
}

#[tokio::test]
async fn future_and_expired_cursors_return_typed_errors_and_watcher_recovers_via_snapshot() {
    let (_tmp, root) = test_profile_dir("cursor-errors-recovery");
    let svc = start_service(&root).await.expect("start service");
    svc.store.register_fixture_project("policies").unwrap();
    svc.store
        .register_fixture_source("policies", "policy-old", None)
        .unwrap();
    svc.store
        .register_fixture_source("policies", "policy-new", None)
        .unwrap();

    let client = ApiClient::connect(&root).await.expect("connect");
    let run_id = client
        .submit_task("c22.cursor.001", &sample_submit())
        .await
        .expect("submit")
        .data
        .run_id;

    // Advance to seq 3 (running -> verifying).
    svc.store
        .transition_run(
            run_id,
            RunState::Running,
            EventKind::StateChanged,
            None,
            None,
        )
        .unwrap();
    svc.store
        .transition_run(
            run_id,
            RunState::Verifying,
            EventKind::StateChanged,
            None,
            None,
        )
        .unwrap();

    // Future cursor (after = 4 > cursor_seq = 3) => 400 invalid_cursor.
    let err_future = match client.open_watch(run_id, 4).await {
        Ok(_) => panic!("future cursor must fail"),
        Err(err) => err,
    };
    assert_eq!(err_future.code(), "invalid_cursor");

    // Negative cursor => 400 invalid_cursor.
    let err_neg = match client.open_watch(run_id, -1).await {
        Ok(_) => panic!("negative cursor must fail"),
        Err(err) => err,
    };
    assert_eq!(err_neg.code(), "invalid_cursor");

    // Open a RunWatcher at after = 0; read seq 1, then advance retention floor to 3 while open!
    let mut watcher = client.watch_run(run_id, Some(0));
    let first = watcher.next_item().await.expect("seq 1").expect("some");
    assert!(matches!(first, WatchItem::Event(ref ev) if ev.seq == 1));

    // Also test direct cursor_expired admission on a fresh stream after pruning < 3.
    let pruned_snap = svc
        .store
        .prune_run_events_before(run_id, 3)
        .expect("prune before 3");
    assert_eq!(pruned_snap.min_retained_seq, 3);

    // Direct open_watch with after = 1 (< min_retained_seq - 1) => 410 cursor_expired with details.
    let err_expired = match client.open_watch(run_id, 1).await {
        Ok(_) => panic!("expired cursor must fail"),
        Err(err) => err,
    };
    assert_eq!(err_expired.code(), "cursor_expired");
    assert_eq!(err_expired.cursor_expired_details(), Some((3, 3)));

    // Boundary check: after = 2 (wants seq >= 3 == min_retained_seq) is valid!
    let mut boundary_stream = client
        .open_watch(run_id, 2)
        .await
        .expect("after=2 at floor 3 must succeed");
    let boundary_ev = boundary_stream
        .next_event()
        .await
        .expect("read boundary event")
        .expect("seq 3");
    assert_eq!(boundary_ev.seq, 3);
    drop(boundary_stream);

    // Now test RunWatcher recovery from expired cursor:
    let mut expired_watcher = client.watch_run(run_id, Some(0));
    let refreshed = tokio::time::timeout(Duration::from_secs(5), expired_watcher.next_item())
        .await
        .expect("refresh timeout")
        .expect("refresh error")
        .expect("expected SnapshotRefreshed");
    match refreshed {
        WatchItem::SnapshotRefreshed(snap) => {
            assert_eq!(snap.run_id, run_id);
            assert_eq!(snap.cursor_seq, 3);
            assert_eq!(snap.min_retained_seq, 3);
            assert_eq!(snap.state, RunState::Verifying);
        }
        other => panic!("expected SnapshotRefreshed, got {other:?}"),
    }
    assert_eq!(expired_watcher.last_applied_seq(), 3);

    // Emit terminal seq 4; expired_watcher must resume from cursor 3 and deliver seq 4, then close.
    svc.store
        .transition_run(
            run_id,
            RunState::Failed,
            EventKind::Settled,
            None,
            Some(sample_failed_outcome("check_failed")),
        )
        .unwrap();

    let ev4 = tokio::time::timeout(Duration::from_secs(5), expired_watcher.next_item())
        .await
        .expect("seq 4 timeout")
        .expect("seq 4 error")
        .expect("expected seq 4");
    match ev4 {
        WatchItem::Event(ev) => {
            assert_eq!(ev.seq, 4);
            assert_eq!(ev.state, RunState::Failed);
            assert_eq!(ev.event_type, "settled");
        }
        other => panic!("expected Event(4), got {other:?}"),
    }
    assert!(expired_watcher.next_item().await.expect("eof").is_none());

    // And the earlier watcher (which was open before pruning) finishes cleanly as well.
    drop(watcher);

    shutdown_with_deadline(svc).await;
}

#[tokio::test]
async fn stream_shutdown_closes_open_watch_promptly_and_releases_profile_cleanly() {
    let (_tmp, root) = test_profile_dir("stream-shutdown");
    let svc = start_service(&root).await.expect("start service");
    svc.store.register_fixture_project("policies").unwrap();
    svc.store
        .register_fixture_source("policies", "policy-old", None)
        .unwrap();
    svc.store
        .register_fixture_source("policies", "policy-new", None)
        .unwrap();

    let client = ApiClient::connect(&root).await.expect("connect");
    let run_id = client
        .submit_task("c22.shutdown.001", &sample_submit())
        .await
        .expect("submit")
        .data
        .run_id;

    // Open a live SSE stream on a nonterminal run and read seq 1 so the stream is actively waiting.
    let mut stream = client.open_watch(run_id, 0).await.expect("open_watch");
    let ev1 = stream.next_event().await.expect("ev1").expect("some");
    assert_eq!(ev1.seq, 1);

    let start = Instant::now();
    shutdown_with_deadline(svc).await;
    let elapsed = start.elapsed();
    assert!(
        elapsed < Duration::from_millis(1500),
        "shutdown should close active SSE streams promptly via drain_notify, took {elapsed:?}"
    );

    // The open stream observes clean EOF or transport closure.
    let next = stream.next_event().await;
    assert!(
        matches!(next, Ok(None) | Err(_)),
        "expected closed stream after shutdown, got {next:?}"
    );

    // Successor service acquires the same profile immediately.
    let svc2 = start_service(&root).await.expect("restart service");
    let client2 = ApiClient::connect(&root).await.expect("connect svc2");
    let snap = client2
        .get_run(run_id)
        .await
        .expect("get_run after restart");
    assert_eq!(snap.data.cursor_seq, 1);
    shutdown_with_deadline(svc2).await;
}

#[tokio::test]
async fn v2_profile_upgrades_cleanly_to_v3_and_preserves_admission_receipts() {
    let (_tmp, root) = test_profile_dir("v2-to-v3-upgrade");
    // Bootstrap a clean profile once, then downgrade its SQLite schema to v2 with a C2.1 task/run/receipt.
    let svc0 = start_service(&root).await.expect("bootstrap profile");
    let profile_id = svc0.profile_id;
    shutdown_with_deadline(svc0).await;

    let db_path = root.join("state.sqlite");
    std::fs::remove_file(&db_path).expect("remove v3 db");
    let task_id = Uuid::new_v4();
    let run_id = Uuid::new_v4();
    {
        let conn = Connection::open(&db_path).expect("open v2 db");
        conn.execute_batch(
            "PRAGMA foreign_keys = ON;
             CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             CREATE TABLE fixture_projects (
                 profile_id TEXT NOT NULL, project_id TEXT NOT NULL,
                 grant_active INTEGER NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL,
                 PRIMARY KEY (profile_id, project_id)
             );
             CREATE TABLE fixture_sources (
                 profile_id TEXT NOT NULL, project_id TEXT NOT NULL, source_id TEXT NOT NULL,
                 source_path TEXT, grant_active INTEGER NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL,
                 PRIMARY KEY (profile_id, project_id, source_id)
             );
             CREATE TABLE tasks (
                 task_id TEXT PRIMARY KEY, profile_id TEXT NOT NULL, project_id TEXT NOT NULL,
                 goal TEXT NOT NULL, source_ids_json TEXT NOT NULL, created_at TEXT NOT NULL
             );
             CREATE TABLE runs (
                 run_id TEXT PRIMARY KEY, task_id TEXT NOT NULL, profile_id TEXT NOT NULL,
                 attempt_number INTEGER NOT NULL, parent_run_id TEXT, state TEXT NOT NULL,
                 cancel_requested INTEGER NOT NULL DEFAULT 0, cursor_seq INTEGER NOT NULL,
                 min_retained_seq INTEGER NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL
             );
             CREATE TABLE run_events (
                 run_id TEXT NOT NULL, seq INTEGER NOT NULL, event_type TEXT NOT NULL,
                 state TEXT NOT NULL, occurred_at TEXT NOT NULL, payload_json TEXT NOT NULL DEFAULT '{}',
                 PRIMARY KEY (run_id, seq)
             );
             CREATE TABLE idempotency_receipts (
                 profile_id TEXT NOT NULL, command TEXT NOT NULL, idempotency_key TEXT NOT NULL,
                 payload_version INTEGER NOT NULL, semantic_payload_json TEXT NOT NULL,
                 task_id TEXT NOT NULL, run_id TEXT NOT NULL, created_at TEXT NOT NULL,
                 PRIMARY KEY (profile_id, command, idempotency_key)
             );",
        )
        .expect("create v2 schema");
        let now = "2026-12-15T01:00:00Z";
        let payload_json = serde_json::json!({
            "version": 1,
            "project_id": "policies",
            "goal": "Compare policy revisions.",
            "source_ids": ["policy-old", "policy-new"]
        })
        .to_string();
        conn.execute(
            "INSERT INTO meta (key, value) VALUES ('profile_id', ?1), ('db_schema_version', '2')",
            params![profile_id.to_string()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO tasks VALUES (?1, ?2, 'policies', 'Compare policy revisions.', '[\"policy-old\",\"policy-new\"]', ?3)",
            params![task_id.to_string(), profile_id.to_string(), now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO runs VALUES (?1, ?2, ?3, 1, NULL, 'queued', 0, 1, 1, ?4, ?4)",
            params![
                run_id.to_string(),
                task_id.to_string(),
                profile_id.to_string(),
                now
            ],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO run_events VALUES (?1, 1, 'admitted', 'queued', ?2, '{}')",
            params![run_id.to_string(), now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO idempotency_receipts VALUES (?1, 'submit', 'c21.preserved:001', 1, ?2, ?3, ?4, ?5)",
            params![profile_id.to_string(), payload_json, task_id.to_string(), run_id.to_string(), now],
        )
        .unwrap();
    }

    // Start C2.2 service: upgrades v2 -> v3 and preserves profile_id, run, event, and receipt.
    let svc = start_service(&root).await.expect("upgrade v2 -> v3");
    assert_eq!(svc.profile_id, profile_id);
    let client = ApiClient::connect(&root).await.expect("connect");

    let status = client.status().await.expect("status");
    assert_eq!(status.data.schema_version, apollo_core::DB_SCHEMA_VERSION);

    let snap = client.get_run(run_id).await.expect("get_run").data;
    assert_eq!(snap.task_id, task_id);
    assert_eq!(snap.run_id, run_id);
    assert_eq!(snap.cursor_seq, 1);
    assert_eq!(snap.state, RunState::Queued);

    // Original C2.1 admission receipt still replays cleanly.
    let replay = client
        .submit_task("c21.preserved:001", &sample_submit())
        .await
        .expect("replay preserved receipt");
    assert!(replay.data.replayed);
    assert_eq!(replay.data.task_id, task_id);
    assert_eq!(replay.data.run_id, run_id);

    shutdown_with_deadline(svc).await;
}

#[tokio::test]
async fn watch_at_already_consumed_terminal_cursor_completes_with_zero_events() {
    let (_tmp, root) = test_profile_dir("watch-terminal-cursor");
    let disconnect_after = Arc::new(AtomicI64::new(0));
    let svc = start_service_with_metrics(
        &root,
        ListenerMetrics {
            fixture_hooks: FixtureHooks {
                watch_disconnect_after_seq: Some(Arc::clone(&disconnect_after)),
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .await
    .expect("start service");
    svc.store.register_fixture_project("policies").unwrap();
    svc.store
        .register_fixture_source("policies", "policy-old", None)
        .unwrap();
    svc.store
        .register_fixture_source("policies", "policy-new", None)
        .unwrap();

    let client = ApiClient::connect(&root).await.expect("connect");
    let run_id = client
        .submit_task("c22.term.cursor:001", &sample_submit())
        .await
        .expect("submit")
        .data
        .run_id;

    // Stop the queued run so it settles at cursor_seq = 2 (cancelled).
    let stopped = client.stop_run(run_id).await.expect("stop queued").data;
    assert_eq!(stopped.state, RunState::Cancelled);
    assert_eq!(stopped.cursor_seq, 2);

    // 1. watch_from_snapshot on the terminal snapshot completes immediately with zero events.
    let mut watcher_from_snap = client.watch_from_snapshot(&stopped);
    let first = tokio::time::timeout(Duration::from_secs(5), watcher_from_snap.next_item())
        .await
        .expect("watch_from_snapshot timeout")
        .expect("watch_from_snapshot must not error on empty terminal stream");
    assert!(first.is_none());
    assert!(watcher_from_snap.is_terminal());
    assert_eq!(watcher_from_snap.last_applied_seq(), 2);

    // 2. Explicit after=2 on the terminal run also completes cleanly with zero events.
    let mut watcher_explicit = client.watch_run(run_id, Some(2));
    let first_explicit = tokio::time::timeout(Duration::from_secs(5), watcher_explicit.next_item())
        .await
        .expect("watch_run(after=2) timeout")
        .expect("watch_run(after=2) must not error on empty terminal stream");
    assert!(first_explicit.is_none());
    assert!(watcher_explicit.is_terminal());
    assert_eq!(watcher_explicit.last_applied_seq(), 2);

    // 3. Disconnect BEFORE the final cursor (after seq 1 when terminal cursor is 2) MUST replay seq 2.
    disconnect_after.store(1, Ordering::SeqCst);
    let mut watcher_replay = client.watch_run(run_id, Some(0));
    let mut seqs = Vec::new();
    while let Some(item) = tokio::time::timeout(Duration::from_secs(5), watcher_replay.next_item())
        .await
        .expect("replay timeout")
        .expect("replay error")
    {
        match item {
            WatchItem::Event(ev) => seqs.push(ev.seq),
            WatchItem::SnapshotRefreshed(s) => panic!("unexpected refresh: {s:?}"),
        }
    }
    assert_eq!(disconnect_after.load(Ordering::SeqCst), 0);
    assert_eq!(seqs, vec![1, 2]);
    assert!(watcher_replay.is_terminal());

    shutdown_with_deadline(svc).await;
}

#[tokio::test]
async fn wait_for_run_continues_watching_when_waiting_event_races_with_concurrent_resume() {
    let (_tmp, root) = test_profile_dir("wait-for-run-race");
    let get_run_counter = Arc::new(AtomicUsize::new(0));
    let svc = start_service_with_metrics(
        &root,
        ListenerMetrics {
            fixture_hooks: FixtureHooks {
                get_run_counter: Some(Arc::clone(&get_run_counter)),
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .await
    .expect("start service");
    svc.store.register_fixture_project("policies").unwrap();
    svc.store
        .register_fixture_source("policies", "policy-old", None)
        .unwrap();
    svc.store
        .register_fixture_source("policies", "policy-new", None)
        .unwrap();

    let client = ApiClient::connect(&root).await.expect("connect");
    let run_id = client
        .submit_task("c22.wait.race:001", &sample_submit())
        .await
        .expect("submit")
        .data
        .run_id;

    // Start wait_for_run while run is queued (seq 1).
    let client_wait = client.clone();
    let wait_handle = tokio::spawn(async move { client_wait.wait_for_run(run_id).await });

    // Wait deterministically until wait_for_run completes its initial GET /v1/runs/{run_id}.
    tokio::time::timeout(Duration::from_secs(5), async {
        while get_run_counter.load(Ordering::SeqCst) < 1 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("initial get_run should execute");

    // Advance queued -> running (2) -> waiting_for_input (3) -> running (4) atomically in sequence
    // so the SSE stream delivers the waiting_for_input event (seq 3), triggering wait_for_run's
    // follow-up GET, which observes the already-resumed active Running snapshot (seq 4).
    svc.store
        .transition_run(
            run_id,
            RunState::Running,
            EventKind::StateChanged,
            None,
            None,
        )
        .unwrap();
    let decision = DecisionPrompt {
        decision_id: Uuid::new_v4(),
        run_id,
        kind: "select_source".into(),
        option_ids: vec!["policy-new".into()],
        expires_at: "2099-01-01T00:00:00Z".into(),
    };
    svc.store
        .transition_run(
            run_id,
            RunState::WaitingForInput,
            EventKind::DecisionRequested,
            Some(decision),
            None,
        )
        .unwrap();
    svc.store
        .transition_run(
            run_id,
            RunState::Running,
            EventKind::DecisionResolved,
            None,
            None,
        )
        .unwrap();

    // Wait deterministically until wait_for_run has performed the follow-up GET (counter >= 2)
    // and confirm it did NOT return the active Running snapshot!
    tokio::time::timeout(Duration::from_secs(5), async {
        while get_run_counter.load(Ordering::SeqCst) < 2 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("follow-up get_run after waiting event should execute");
    tokio::time::sleep(Duration::from_millis(25)).await;
    assert!(
        !wait_handle.is_finished(),
        "wait_for_run must keep watching when follow-up snapshot is active Running"
    );

    // Now finish the run: verifying (5) -> succeeded (6).
    svc.store
        .transition_run(
            run_id,
            RunState::Verifying,
            EventKind::StateChanged,
            None,
            None,
        )
        .unwrap();
    svc.store
        .transition_run(
            run_id,
            RunState::Succeeded,
            EventKind::Settled,
            None,
            Some(sample_succeeded_outcome()),
        )
        .unwrap();

    let final_snap = tokio::time::timeout(Duration::from_secs(5), wait_handle)
        .await
        .expect("wait_for_run should finish after terminal state")
        .expect("join wait_for_run")
        .expect("wait_for_run result");
    assert_eq!(final_snap.run_id, run_id);
    assert_eq!(final_snap.state, RunState::Succeeded);
    assert_eq!(final_snap.cursor_seq, 6);

    shutdown_with_deadline(svc).await;
}
