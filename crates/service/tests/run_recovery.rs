use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use apollo_client::{ApiClient, WatchItem};
use apollo_core::runs::{EventKind, JournalPhase, JournalRecord};
use apollo_core::sources::sha256_hex;
use apollo_core::wire::{
    ArtifactRef, Check, DecisionPrompt, EvidenceRef, Outcome, RunState, Submit,
    TerminalOutcomeState,
};
use apollo_service::api::{FixtureHooks, MutationFaultControl, MutationFaultKind};
use apollo_service::bootstrap::{
    start_service, start_service_with_metrics, ListenerMetrics, RunningService,
};
use apollo_service::executor::publish_report_no_replace;
use tempfile::TempDir;
use uuid::Uuid;

fn test_profile_dir(name: &str) -> (TempDir, std::path::PathBuf) {
    let dir = tempfile::Builder::new()
        .prefix(&format!("apollo-c23-{name}-"))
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

fn sample_submit(goal: &str) -> Submit {
    Submit {
        project_id: "policies".into(),
        goal: goal.into(),
        source_ids: vec!["policy-old".into(), "policy-new".into()],
    }
}

fn sample_evidence() -> EvidenceRef {
    EvidenceRef {
        ref_id: Uuid::new_v4(),
        sha256: Some("a".repeat(64)),
        kind: Some("source_snapshot".into()),
    }
}

fn sample_report() -> ArtifactRef {
    ArtifactRef {
        ref_id: Uuid::new_v4(),
        sha256: Some("b".repeat(64)),
        kind: Some("report".into()),
    }
}

fn sample_passed_checks(ev: &EvidenceRef) -> Vec<Check> {
    vec![Check {
        code: "citation_resolves".into(),
        status: "passed".into(),
        evidence: vec![ev.clone()],
        extra: Default::default(),
    }]
}

fn sample_succeeded_outcome() -> Outcome {
    let ev = sample_evidence();
    Outcome {
        state: TerminalOutcomeState::Succeeded,
        reason: None,
        checks: sample_passed_checks(&ev),
        report: Some(sample_report()),
        evidence: vec![ev],
        reconciliation_required: false,
        extra: Default::default(),
    }
}

fn register_default_grants(svc: &RunningService) {
    svc.store.register_fixture_project("policies").unwrap();
    svc.store
        .register_fixture_source("policies", "policy-old", None)
        .unwrap();
    svc.store
        .register_fixture_source("policies", "policy-new", None)
        .unwrap();
}

#[tokio::test]
async fn stop_handles_queued_waiting_in_flight_repeated_terminal_and_revoked_grants() {
    let (_tmp, root) = test_profile_dir("stop-lifecycle");
    let svc = start_service(&root).await.expect("start service");
    register_default_grants(&svc);

    let client = ApiClient::connect(&root).await.expect("connect");
    let caps = client
        .capabilities(client.negotiated_version())
        .await
        .expect("capabilities");
    assert_eq!(caps.data.features.get("stop"), Some(&true));
    assert_eq!(caps.data.features.get("retry"), Some(&true));

    // 1. Stop on queued run settles immediately as cancelled.
    let run_queued = client
        .submit_task("c23.stop.q:001", &sample_submit("Queued stop"))
        .await
        .unwrap()
        .data
        .run_id;
    let stopped = client.stop_run(run_queued).await.expect("stop queued").data;
    assert_eq!(stopped.state, RunState::Cancelled);
    assert!(stopped.cancel_requested);
    assert_eq!(stopped.cursor_seq, 2);
    assert_eq!(
        stopped.outcome.as_ref().unwrap().reason.as_deref(),
        Some("stop_requested")
    );

    // 2. Stop on terminal run returns 409 already_terminal with terminal Snapshot in details and adds no event.
    let err_term = client
        .stop_run(run_queued)
        .await
        .expect_err("terminal stop must fail");
    assert_eq!(err_term.code(), "already_terminal");
    let term_snap = err_term
        .already_terminal_snapshot()
        .expect("already_terminal must include typed Snapshot in details");
    assert_eq!(term_snap.run_id, run_queued);
    assert_eq!(term_snap.state, RunState::Cancelled);
    assert_eq!(term_snap.cursor_seq, 2);

    // 3. Stop on active running run persists cancel_requested once; repeated Stop adds no event.
    let run_active = client
        .submit_task("c23.stop.a:001", &sample_submit("Active stop"))
        .await
        .unwrap()
        .data
        .run_id;
    svc.store
        .transition_run(
            run_active,
            RunState::Running,
            EventKind::StateChanged,
            None,
            None,
        )
        .unwrap();
    let stop1 = client.stop_run(run_active).await.expect("first stop").data;
    assert_eq!(stop1.state, RunState::Running);
    assert!(stop1.cancel_requested);
    assert_eq!(stop1.cursor_seq, 3);

    let stop2 = client
        .stop_run(run_active)
        .await
        .expect("repeated in-flight stop")
        .data;
    assert_eq!(stop2.state, RunState::Running);
    assert!(stop2.cancel_requested);
    assert_eq!(stop2.cursor_seq, 3, "repeated in-flight Stop adds no event");

    // Commit cutoff: after cancel_requested, verifying cannot transition to succeeded.
    svc.store
        .transition_run(
            run_active,
            RunState::Verifying,
            EventKind::StateChanged,
            None,
            None,
        )
        .unwrap();
    assert!(
        svc.store
            .transition_run(
                run_active,
                RunState::Succeeded,
                EventKind::Settled,
                None,
                Some(sample_succeeded_outcome()),
            )
            .is_err(),
        "Stop won before final receipt; run cannot succeed"
    );

    // 4. Stop on waiting_for_input settles immediately even AFTER source grant revocation.
    let run_wait = client
        .submit_task("c23.stop.w:001", &sample_submit("Waiting stop"))
        .await
        .unwrap()
        .data
        .run_id;
    svc.store
        .transition_run(
            run_wait,
            RunState::Running,
            EventKind::StateChanged,
            None,
            None,
        )
        .unwrap();
    let decision = DecisionPrompt {
        decision_id: Uuid::new_v4(),
        run_id: run_wait,
        kind: "select_source".into(),
        option_ids: vec!["policy-new".into()],
        expires_at: "2099-01-01T00:00:00Z".into(),
    };
    svc.store
        .transition_run(
            run_wait,
            RunState::WaitingForInput,
            EventKind::DecisionRequested,
            Some(decision),
            None,
        )
        .unwrap();
    svc.store
        .revoke_fixture_source("policies", "policy-new")
        .unwrap();

    let wait_stopped = client
        .stop_run(run_wait)
        .await
        .expect("Stop must remain available after grant revocation")
        .data;
    assert_eq!(wait_stopped.state, RunState::Cancelled);
    assert!(wait_stopped.decision.is_none());
    assert!(wait_stopped.outcome.as_ref().unwrap().report.is_none());

    shutdown_with_deadline(svc).await;
}

#[tokio::test]
async fn startup_recovery_classifies_queued_waiting_and_active_journal_states_without_new_attempts()
{
    let (_tmp, root) = test_profile_dir("startup-recovery");
    let svc1 = start_service(&root).await.expect("start svc1");
    register_default_grants(&svc1);
    svc1.store.register_fixture_project("revoked_proj").unwrap();
    svc1.store
        .register_fixture_source("revoked_proj", "src-a", None)
        .unwrap();

    let client1 = ApiClient::connect(&root).await.expect("connect svc1");

    // 1. Queued (no stop) -> stays queued.
    let r_queued = client1
        .submit_task("c23.rec.1", &sample_submit("Stay queued"))
        .await
        .unwrap()
        .data
        .run_id;

    // 2. Waiting (future expiry) -> stays waiting_for_input.
    let r_wait_ok = client1
        .submit_task("c23.rec.2", &sample_submit("Stay waiting"))
        .await
        .unwrap()
        .data
        .run_id;
    svc1.store
        .transition_run(
            r_wait_ok,
            RunState::Running,
            EventKind::StateChanged,
            None,
            None,
        )
        .unwrap();
    svc1.store
        .transition_run(
            r_wait_ok,
            RunState::WaitingForInput,
            EventKind::DecisionRequested,
            Some(DecisionPrompt {
                decision_id: Uuid::new_v4(),
                run_id: r_wait_ok,
                kind: "select_source".into(),
                option_ids: vec!["policy-new".into()],
                expires_at: "2099-01-01T00:00:00Z".into(),
            }),
            None,
        )
        .unwrap();

    // 3. Waiting (expired decision) -> settles failed(decision_expired).
    let r_wait_exp = client1
        .submit_task("c23.rec.3", &sample_submit("Expired waiting"))
        .await
        .unwrap()
        .data
        .run_id;
    svc1.store
        .transition_run(
            r_wait_exp,
            RunState::Running,
            EventKind::StateChanged,
            None,
            None,
        )
        .unwrap();
    svc1.store
        .transition_run(
            r_wait_exp,
            RunState::WaitingForInput,
            EventKind::DecisionRequested,
            Some(DecisionPrompt {
                decision_id: Uuid::new_v4(),
                run_id: r_wait_exp,
                kind: "select_source".into(),
                option_ids: vec!["policy-new".into()],
                expires_at: "2020-01-01T00:00:00Z".into(),
            }),
            None,
        )
        .unwrap();

    // 4. Running (EffectAbsent) -> settles interrupted(service_restarted, reconciliation_required=false).
    let r_running = client1
        .submit_task("c23.rec.4", &sample_submit("Running absent"))
        .await
        .unwrap()
        .data
        .run_id;
    svc1.store
        .transition_run(
            r_running,
            RunState::Running,
            EventKind::StateChanged,
            None,
            None,
        )
        .unwrap();

    // 5. Verifying (PublishedOwned + passed checks + active grants + no Stop) -> settles succeeded with report.
    let r_ver_ok = client1
        .submit_task("c23.rec.5", &sample_submit("Verifying owned ok"))
        .await
        .unwrap()
        .data
        .run_id;
    svc1.store
        .transition_run(
            r_ver_ok,
            RunState::Running,
            EventKind::StateChanged,
            None,
            None,
        )
        .unwrap();
    svc1.store
        .transition_run(
            r_ver_ok,
            RunState::Verifying,
            EventKind::StateChanged,
            None,
            None,
        )
        .unwrap();
    let ev5 = sample_evidence();
    let rep5_bytes = b"# Recovered Report\n\nVerified owned bytes.\n";
    let rep5_sha = sha256_hex(rep5_bytes);
    let rep5_ref_id = Uuid::new_v4();
    let rep5 = ArtifactRef {
        ref_id: rep5_ref_id,
        sha256: Some(rep5_sha.clone()),
        kind: Some("report".into()),
    };
    let rep5_rel = format!("artifacts/{r_ver_ok}/{rep5_ref_id}.md");
    let rep5_full = root
        .join("artifacts")
        .join(r_ver_ok.to_string())
        .join(format!("{rep5_ref_id}.md"));
    svc1.store
        .record_publication_intent(
            r_ver_ok,
            rep5_ref_id,
            &rep5_rel,
            &rep5_sha,
            &sample_passed_checks(&ev5),
            &[ev5],
            None,
        )
        .unwrap();
    let rep5_identity =
        publish_report_no_replace(&root, r_ver_ok, rep5_ref_id, &rep5_full, rep5_bytes).unwrap();
    svc1.store
        .record_published_ownership(r_ver_ok, rep5_identity)
        .unwrap();

    // 6. Verifying (PublishedOwned + Stop) -> settles cancelled(stop_requested), no report exposed.
    let r_ver_stop = client1
        .submit_task("c23.rec.6", &sample_submit("Verifying owned stop"))
        .await
        .unwrap()
        .data
        .run_id;
    svc1.store
        .transition_run(
            r_ver_stop,
            RunState::Running,
            EventKind::StateChanged,
            None,
            None,
        )
        .unwrap();
    svc1.store
        .transition_run(
            r_ver_stop,
            RunState::Verifying,
            EventKind::StateChanged,
            None,
            None,
        )
        .unwrap();
    let ev6 = sample_evidence();
    let rep6_bytes = b"# Stopped Report\n\nOwned bytes quarantined on Stop.\n";
    let rep6_sha = sha256_hex(rep6_bytes);
    let rep6_ref_id = Uuid::new_v4();
    let rep6_rel = format!("artifacts/{r_ver_stop}/{rep6_ref_id}.md");
    let rep6_full = root
        .join("artifacts")
        .join(r_ver_stop.to_string())
        .join(format!("{rep6_ref_id}.md"));
    svc1.store
        .record_publication_intent(
            r_ver_stop,
            rep6_ref_id,
            &rep6_rel,
            &rep6_sha,
            &sample_passed_checks(&ev6),
            &[ev6],
            None,
        )
        .unwrap();
    let rep6_identity =
        publish_report_no_replace(&root, r_ver_stop, rep6_ref_id, &rep6_full, rep6_bytes).unwrap();
    svc1.store
        .record_published_ownership(r_ver_stop, rep6_identity)
        .unwrap();
    client1.stop_run(r_ver_stop).await.unwrap();

    // 7. Verifying (PublishedOwned + revoked grant) -> settles failed(grant_revoked), no report.
    let r_ver_revoked = client1
        .submit_task(
            "c23.rec.7",
            &Submit {
                project_id: "revoked_proj".into(),
                goal: "Verifying revoked".into(),
                source_ids: vec!["src-a".into()],
            },
        )
        .await
        .unwrap()
        .data
        .run_id;
    svc1.store
        .transition_run(
            r_ver_revoked,
            RunState::Running,
            EventKind::StateChanged,
            None,
            None,
        )
        .unwrap();
    svc1.store
        .transition_run(
            r_ver_revoked,
            RunState::Verifying,
            EventKind::StateChanged,
            None,
            None,
        )
        .unwrap();
    let ev7 = sample_evidence();
    let rep7_bytes = b"# Revoked Report\n\nOwned bytes quarantined on grant revocation.\n";
    let rep7_sha = sha256_hex(rep7_bytes);
    let rep7_ref_id = Uuid::new_v4();
    let rep7_rel = format!("artifacts/{r_ver_revoked}/{rep7_ref_id}.md");
    let rep7_full = root
        .join("artifacts")
        .join(r_ver_revoked.to_string())
        .join(format!("{rep7_ref_id}.md"));
    svc1.store
        .record_publication_intent(
            r_ver_revoked,
            rep7_ref_id,
            &rep7_rel,
            &rep7_sha,
            &sample_passed_checks(&ev7),
            &[ev7],
            None,
        )
        .unwrap();
    let rep7_identity =
        publish_report_no_replace(&root, r_ver_revoked, rep7_ref_id, &rep7_full, rep7_bytes)
            .unwrap();
    svc1.store
        .record_published_ownership(r_ver_revoked, rep7_identity)
        .unwrap();
    svc1.store
        .revoke_fixture_source("revoked_proj", "src-a")
        .unwrap();

    // 8. Verifying (Ambiguous + Stop) -> settles interrupted(reconciliation_required=true), blocks retry.
    let r_ambig = client1
        .submit_task("c23.rec.8", &sample_submit("Verifying ambiguous"))
        .await
        .unwrap()
        .data
        .run_id;
    svc1.store
        .transition_run(
            r_ambig,
            RunState::Running,
            EventKind::StateChanged,
            None,
            None,
        )
        .unwrap();
    svc1.store
        .transition_run(
            r_ambig,
            RunState::Verifying,
            EventKind::StateChanged,
            None,
            None,
        )
        .unwrap();
    let ev8 = sample_evidence();
    svc1.store
        .record_journal_entry(
            r_ambig,
            &JournalRecord {
                phase: Some(JournalPhase::Ambiguous),
                target_id: Some(Uuid::new_v4().to_string()),
                expected_sha256: Some("c".repeat(64)),
                checks: sample_passed_checks(&ev8),
                evidence: vec![ev8],
                report: None,
            },
        )
        .unwrap();
    client1.stop_run(r_ambig).await.unwrap();

    // Restart service: recovery runs before listener accepts any mutations.
    shutdown_with_deadline(svc1).await;
    let svc2 = start_service(&root).await.expect("restart svc2");
    let client2 = ApiClient::connect(&root).await.expect("connect svc2");

    // Verify zero new attempts were created by restart (still exactly 8 runs).
    let run_count: i64 = svc2
        .store
        .with_connection(|conn| Ok(conn.query_row("SELECT COUNT(*) FROM runs", [], |r| r.get(0))?))
        .unwrap();
    assert_eq!(run_count, 8, "restarts must never create new attempts");

    // Check every recovered run.
    assert_eq!(
        client2.get_run(r_queued).await.unwrap().data.state,
        RunState::Queued
    );
    assert_eq!(
        client2.get_run(r_wait_ok).await.unwrap().data.state,
        RunState::WaitingForInput
    );

    let s_exp = client2.get_run(r_wait_exp).await.unwrap().data;
    assert_eq!(s_exp.state, RunState::Failed);
    assert!(s_exp.decision.is_none());
    assert_eq!(
        s_exp.outcome.as_ref().unwrap().reason.as_deref(),
        Some("decision_expired")
    );

    let s_run = client2.get_run(r_running).await.unwrap().data;
    assert_eq!(s_run.state, RunState::Interrupted);
    assert!(!s_run.outcome.as_ref().unwrap().reconciliation_required);

    let s_ok = client2.get_run(r_ver_ok).await.unwrap().data;
    assert_eq!(s_ok.state, RunState::Succeeded);
    assert_eq!(s_ok.outcome.as_ref().unwrap().report.as_ref(), Some(&rep5));

    let s_stop = client2.get_run(r_ver_stop).await.unwrap().data;
    assert_eq!(s_stop.state, RunState::Cancelled);
    assert!(s_stop.outcome.as_ref().unwrap().report.is_none());

    let s_rev = client2.get_run(r_ver_revoked).await.unwrap().data;
    assert_eq!(s_rev.state, RunState::Failed);
    assert_eq!(
        s_rev.outcome.as_ref().unwrap().reason.as_deref(),
        Some("grant_revoked")
    );
    assert!(s_rev.outcome.as_ref().unwrap().report.is_none());

    let s_amb = client2.get_run(r_ambig).await.unwrap().data;
    assert_eq!(s_amb.state, RunState::Interrupted);
    assert!(s_amb.outcome.as_ref().unwrap().reconciliation_required);
    assert!(s_amb.outcome.as_ref().unwrap().report.is_none());
    assert!(!s_amb.outcome.as_ref().unwrap().evidence.is_empty());

    // Ambiguous prior effect blocks explicit retry with 409 reconciliation_required.
    let err_amb = client2
        .retry_run(r_ambig, "c23.retry.ambig:001")
        .await
        .expect_err("ambiguous effect must block retry");
    assert_eq!(err_amb.code(), "reconciliation_required");

    // Clean interrupted run IS eligible for explicit retry.
    let retried = client2
        .retry_run(r_running, "c23.retry.clean:001")
        .await
        .expect("clean interrupted run can retry")
        .data;
    assert!(!retried.replayed);
    assert_ne!(retried.run_id, r_running);

    shutdown_with_deadline(svc2).await;
}

#[tokio::test]
async fn retry_enforces_eligibility_preserves_prior_attempts_and_handles_idempotency_and_revocation(
) {
    let (_tmp, root) = test_profile_dir("retry-eligibility");
    let svc = start_service(&root).await.expect("start service");
    register_default_grants(&svc);
    let client = ApiClient::connect(&root).await.expect("connect");

    let adm1 = client
        .submit_task("c23.elig.sub:001", &sample_submit("Retry test"))
        .await
        .unwrap()
        .data;
    let run1 = adm1.run_id;

    // Active run cannot be retried -> run_already_active.
    let err_active = client
        .retry_run(run1, "c23.elig.r1:active")
        .await
        .expect_err("active run cannot retry");
    assert_eq!(err_active.code(), "run_already_active");

    // Stop run1 so it is cancelled and eligible for retry.
    client.stop_run(run1).await.unwrap();

    // Retry run1 -> creates attempt 2 with parent_run_id = run1.
    let adm2 = client
        .retry_run(run1, "c23.elig.r1:001")
        .await
        .expect("retry run1")
        .data;
    assert!(!adm2.replayed);
    assert_eq!(adm2.task_id, adm1.task_id);
    assert_ne!(adm2.run_id, run1);
    let run2 = adm2.run_id;

    // Prior attempt run1 remains readable by exact run ID.
    let snap1 = client.get_run(run1).await.unwrap().data;
    assert_eq!(snap1.attempt_number, 1);
    assert_eq!(snap1.state, RunState::Cancelled);
    let snap2 = client.get_run(run2).await.unwrap().data;
    assert_eq!(snap2.attempt_number, 2);
    assert_eq!(snap2.parent_run_id, Some(run1));
    assert_eq!(snap2.state, RunState::Queued);

    // While successor run2 is queued/active:
    // - Fresh-key retry of old run1 MUST return stale_attempt (not run_already_active).
    // - Fresh-key retry of active latest run2 MUST return run_already_active.
    // - Equivalent-key replay of the original retry of run1 MUST return the original receipt.
    let err_stale_while_queued = client
        .retry_run(run1, "c23.elig.stale.queued:001")
        .await
        .expect_err(
            "fresh-key retry of old run while successor is queued must return stale_attempt",
        );
    assert_eq!(err_stale_while_queued.code(), "stale_attempt");

    let err_active_run2 = client
        .retry_run(run2, "c23.elig.active.run2:001")
        .await
        .expect_err("fresh-key retry of active latest run must return run_already_active");
    assert_eq!(err_active_run2.code(), "run_already_active");

    let replay_while_queued = client
        .retry_run(run1, "c23.elig.r1:001")
        .await
        .expect("equivalent-key replay while successor is queued must return original receipt")
        .data;
    assert!(replay_while_queued.replayed);
    assert_eq!(replay_while_queued.run_id, run2);

    // Stop run2 so no attempt is active; retrying stale run1 with a new key -> stale_attempt.
    client.stop_run(run2).await.unwrap();
    let err_stale = client
        .retry_run(run1, "c23.elig.stale:001")
        .await
        .expect_err("stale attempt must fail");
    assert_eq!(err_stale.code(), "stale_attempt");

    // Reusing the original retry key with a different target run_id -> idempotency_conflict.
    let err_conflict = client
        .retry_run(run2, "c23.elig.r1:001")
        .await
        .expect_err("different target with same key must conflict");
    assert_eq!(err_conflict.code(), "idempotency_conflict");

    // Revoke a source grant:
    // - Replay of original successful retry key still returns original receipt (replayed=true)!
    // - New retry key fails closed with grant_revoked!
    svc.store
        .revoke_fixture_source("policies", "policy-old")
        .unwrap();
    let replay2 = client
        .retry_run(run1, "c23.elig.r1:001")
        .await
        .expect(
            "replay of original retry receipt must succeed even after state change & revocation",
        )
        .data;
    assert!(replay2.replayed);
    assert_eq!(replay2.task_id, adm1.task_id);
    assert_eq!(replay2.run_id, run2);

    let err_revoked = client
        .retry_run(run2, "c23.elig.r2:revoked")
        .await
        .expect_err("new retry after revocation must fail");
    assert_eq!(err_revoked.code(), "grant_revoked");

    // Re-activate grant, retry run2 -> run3, settle run3 as succeeded, verify retry of succeeded returns already_terminal.
    svc.store
        .register_fixture_source("policies", "policy-old", None)
        .unwrap();
    let run3 = client
        .retry_run(run2, "c23.elig.r2:002")
        .await
        .unwrap()
        .data
        .run_id;
    svc.store
        .transition_run(run3, RunState::Running, EventKind::StateChanged, None, None)
        .unwrap();
    svc.store
        .transition_run(
            run3,
            RunState::Verifying,
            EventKind::StateChanged,
            None,
            None,
        )
        .unwrap();
    svc.store
        .transition_run(
            run3,
            RunState::Succeeded,
            EventKind::Settled,
            None,
            Some(sample_succeeded_outcome()),
        )
        .unwrap();

    let err_succ = client
        .retry_run(run3, "c23.elig.r3:succ")
        .await
        .expect_err("succeeded run cannot retry");
    assert_eq!(err_succ.code(), "already_terminal");
    let succ_snap = err_succ
        .already_terminal_snapshot()
        .expect("already_terminal includes snapshot");
    assert_eq!(succ_snap.run_id, run3);
    assert_eq!(succ_snap.state, RunState::Succeeded);

    shutdown_with_deadline(svc).await;
}

#[tokio::test]
async fn lost_reply_on_retry_and_stop_never_auto_resends_and_explicit_replay_resolves_outcome() {
    let (_tmp, root) = test_profile_dir("lost-reply-stop-retry");
    let post_stop_counter = Arc::new(AtomicUsize::new(0));
    let post_retry_counter = Arc::new(AtomicUsize::new(0));
    let fault = Arc::new(MutationFaultControl::new(
        MutationFaultKind::DropAfterCommit,
    ));

    let svc = start_service_with_metrics(
        &root,
        ListenerMetrics {
            fixture_hooks: FixtureHooks {
                post_stop_counter: Some(Arc::clone(&post_stop_counter)),
                post_retry_counter: Some(Arc::clone(&post_retry_counter)),
                mutation_fault: Some(Arc::clone(&fault)),
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .await
    .expect("start service");
    register_default_grants(&svc);

    let client = ApiClient::connect(&root).await.expect("connect");

    // Submit run1 cleanly (disarm fault first by consuming? Better: submit before arming — wait, fault starts armed,
    // so let's trigger it on Stop of run1? Let's transition run1 via store or submit with a separate test flow:
    // actually DropAfterCommit fires on submit_task if armed! Let's submit first by using a clean client or
    // letting fault fire on submit then re-arming for retry and stop.)
    let err_sub = client
        .submit_task("c23.lost.sub:001", &sample_submit("Lost reply flow"))
        .await
        .expect_err("submit drops after commit");
    assert_eq!(err_sub.code(), "transport_interrupted");
    let run1 = client
        .submit_task("c23.lost.sub:001", &sample_submit("Lost reply flow"))
        .await
        .expect("explicit submit replay")
        .data
        .run_id;

    // 1. Arm DropAfterCommit for Stop on run1.
    fault.arm();
    let err_stop = client
        .stop_run(run1)
        .await
        .expect_err("stop drops after commit");
    assert_eq!(err_stop.code(), "transport_interrupted");
    assert_eq!(
        post_stop_counter.load(Ordering::SeqCst),
        1,
        "Stop must never be automatically resent after transport loss"
    );

    // Explicit repeat of Stop observes already_terminal with the cancelled snapshot.
    let err_stop_repeat = client
        .stop_run(run1)
        .await
        .expect_err("explicit repeat of committed Stop observes already_terminal");
    assert_eq!(err_stop_repeat.code(), "already_terminal");
    let cancelled_snap = err_stop_repeat
        .already_terminal_snapshot()
        .expect("cancelled snapshot in details");
    assert_eq!(cancelled_snap.state, RunState::Cancelled);
    assert_eq!(post_stop_counter.load(Ordering::SeqCst), 2);

    // 2. Arm DropAfterCommit for Retry on run1.
    fault.arm();
    let err_retry = client
        .retry_run(run1, "c23.lost.retry:001")
        .await
        .expect_err("retry drops after commit");
    assert_eq!(err_retry.code(), "transport_interrupted");
    assert_eq!(
        post_retry_counter.load(Ordering::SeqCst),
        1,
        "Retry must never be automatically resent after transport loss"
    );

    // Explicit caller replay with the same key resolves the exact committed attempt!
    let replay_retry = client
        .retry_run(run1, "c23.lost.retry:001")
        .await
        .expect("explicit retry replay")
        .data;
    assert!(replay_retry.replayed);
    assert_ne!(replay_retry.run_id, run1);
    assert_eq!(post_retry_counter.load(Ordering::SeqCst), 2);

    shutdown_with_deadline(svc).await;
}

#[tokio::test]
async fn client_api_end_to_end_handoff_demo_watch_stop_retry() {
    let (_tmp, root) = test_profile_dir("client-handoff-demo");
    let svc = start_service(&root).await.expect("start service");
    register_default_grants(&svc);
    let client = ApiClient::connect(&root).await.expect("connect");

    // 1. Submit -> get_run -> watch_from_snapshot -> stop_run -> terminal event observed.
    let adm1 = client
        .submit_task("c23.demo.sub:001", &sample_submit("Demo workflow"))
        .await
        .unwrap()
        .data;
    let snap1 = client.get_run(adm1.run_id).await.unwrap().data;
    let mut watcher = client.watch_from_snapshot(&snap1);

    let stopped = client.stop_run(adm1.run_id).await.unwrap().data;
    assert_eq!(stopped.state, RunState::Cancelled);

    let item = tokio::time::timeout(Duration::from_secs(5), watcher.next_item())
        .await
        .unwrap()
        .unwrap()
        .expect("expected settled event");
    assert!(matches!(
        item,
        WatchItem::Event(ref ev) if ev.seq == 2 && ev.state == RunState::Cancelled
    ));
    assert!(watcher.next_item().await.unwrap().is_none());

    // 2. Retry -> transition to succeeded -> wait_for_run returns final snapshot.
    let adm2 = client
        .retry_run(adm1.run_id, "c23.demo.retry:001")
        .await
        .unwrap()
        .data;
    let store = svc.store.clone();
    let run2 = adm2.run_id;
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(30)).await;
        store
            .transition_run(run2, RunState::Running, EventKind::StateChanged, None, None)
            .unwrap();
        store
            .transition_run(
                run2,
                RunState::Verifying,
                EventKind::StateChanged,
                None,
                None,
            )
            .unwrap();
        store
            .transition_run(
                run2,
                RunState::Succeeded,
                EventKind::Settled,
                None,
                Some(sample_succeeded_outcome()),
            )
            .unwrap();
    });

    let final_snap = tokio::time::timeout(Duration::from_secs(5), client.wait_for_run(run2))
        .await
        .unwrap()
        .expect("wait_for_run");
    assert_eq!(final_snap.state, RunState::Succeeded);
    assert_eq!(final_snap.attempt_number, 2);
    assert_eq!(final_snap.parent_run_id, Some(adm1.run_id));

    shutdown_with_deadline(svc).await;
}
