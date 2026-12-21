#![cfg(windows)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use apollo_client::ApiClient;
use apollo_core::admission::CallerContext;
use apollo_core::comparison::StagedComparison;
use apollo_core::runs::EventKind;
use apollo_core::sources::sha256_hex;
use apollo_core::wire::{
    Check, DecisionResponse, EvidenceRef, RunState, Submit, TerminalOutcomeState,
};
use apollo_service::api::{FixtureHooks, MutationFaultControl, MutationFaultKind};
use apollo_service::bootstrap::{
    start_service, start_service_with_metrics, ListenerMetrics, RunningService,
};
use apollo_service::executor::{publish_report_no_replace, ExecutionHooks, ExecutorConfig};
use apollo_service::runtime::ManualClock;
use apollo_service::sources::read_retained_blob;
use apollo_service::store::StateStore;
use base64::Engine as _;
use chrono::{Duration as ChronoDuration, TimeZone, Utc};
use tempfile::tempdir;
use tokio::process::Command;
use uuid::Uuid;

fn setup_two_policy_docs(scope: &std::path::Path) -> (Vec<u8>, Vec<u8>) {
    std::fs::create_dir_all(scope).unwrap();
    let old_bytes = b"# Policy v1\n\nRetention: 30 days\nTransport: TLS 1.2\n".to_vec();
    let new_bytes = b"# Policy v2\n\nRetention: 90 days\nTransport: TLS 1.3\n".to_vec();
    std::fs::write(scope.join("old.md"), &old_bytes).unwrap();
    std::fs::write(scope.join("new.md"), &new_bytes).unwrap();
    (old_bytes, new_bytes)
}

fn register_scoped_sources(
    svc: &RunningService,
    project: &str,
    scope: &std::path::Path,
    sources: &[(&str, &str)],
) {
    svc.store
        .register_fixture_project_with_scope(project, scope)
        .unwrap();
    for (id, file) in sources {
        svc.store
            .register_fixture_source(project, id, Some(file))
            .unwrap();
    }
}

#[tokio::test]
async fn decision_zero_for_two_sources_and_replay_creates_no_extra_work() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("data");
    let scope = dir.path().join("scope");
    let (old_bytes, new_bytes) = setup_two_policy_docs(&scope);

    let svc = start_service(&root).await.unwrap();
    register_scoped_sources(
        &svc,
        "policies",
        &scope,
        &[("policy-old", "old.md"), ("policy-new", "new.md")],
    );

    let client = ApiClient::connect(&root).await.unwrap();
    let submit = Submit {
        project_id: "policies".into(),
        goal: "Compare policy revisions".into(),
        source_ids: vec!["policy-old".into(), "policy-new".into()],
    };
    let adm = client
        .submit_task("c32.two:001", &submit)
        .await
        .unwrap()
        .data;
    assert!(!adm.replayed);

    let snap = client.wait_for_run(adm.run_id).await.unwrap();
    assert_eq!(snap.state, RunState::Succeeded);
    assert!(snap.decision.is_none());
    let outcome = snap.outcome.as_ref().expect("outcome present");
    assert_eq!(outcome.state, TerminalOutcomeState::Succeeded);
    assert!(outcome.report.is_some());
    assert_eq!(outcome.evidence.len(), 2);
    assert_eq!(
        outcome.evidence[0].sha256.as_deref(),
        Some(sha256_hex(&old_bytes).as_str())
    );
    assert_eq!(
        outcome.evidence[1].sha256.as_deref(),
        Some(sha256_hex(&new_bytes).as_str())
    );
    assert!(outcome.checks.iter().all(|c| c.status == "passed"));

    // Confirm zero decision_requested events were emitted.
    let mut watcher = client.watch_run(adm.run_id, Some(0));
    let mut event_types = Vec::new();
    while let Some(item) = watcher.next_item().await.unwrap() {
        if let apollo_client::WatchItem::Event(ev) = item {
            event_types.push(ev.event_type);
        }
    }
    assert!(
        !event_types.iter().any(|t| t == "decision_requested"),
        "two-source comparison must emit zero decisions: {event_types:?}"
    );

    // Matching admission replay returns original IDs and creates no extra run/events.
    let replay = client
        .submit_task("c32.two:001", &submit)
        .await
        .unwrap()
        .data;
    assert!(replay.replayed);
    assert_eq!(replay.task_id, adm.task_id);
    assert_eq!(replay.run_id, adm.run_id);

    let run_count: i64 = svc
        .store
        .with_connection(|c| Ok(c.query_row("SELECT COUNT(*) FROM runs", [], |r| r.get(0))?))
        .unwrap();
    assert_eq!(run_count, 1);

    svc.shutdown().await.unwrap();
}

#[tokio::test]
async fn decision_single_source_select_resumes_same_run_and_replays_and_conflicts() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("data");
    let scope = dir.path().join("scope");
    let (old_bytes, new_bytes) = setup_two_policy_docs(&scope);
    std::fs::write(scope.join("alt.md"), b"# Policy Alt\n\nAlternative text.\n").unwrap();

    let svc = start_service(&root).await.unwrap();
    register_scoped_sources(
        &svc,
        "policies",
        &scope,
        &[
            ("policy-old", "old.md"),
            ("policy-new", "new.md"),
            ("policy-alt", "alt.md"),
        ],
    );

    let client = ApiClient::connect(&root).await.unwrap();
    let adm = client
        .submit_task(
            "c32.one:001",
            &Submit {
                project_id: "policies".into(),
                goal: "Compare with missing second source".into(),
                source_ids: vec!["policy-old".into()],
            },
        )
        .await
        .unwrap()
        .data;

    let waiting = client.wait_for_run(adm.run_id).await.unwrap();
    assert_eq!(waiting.state, RunState::WaitingForInput);
    let decision = waiting.decision.as_ref().expect("decision prompt");
    assert_eq!(decision.run_id, adm.run_id);
    assert_eq!(decision.kind, "select_source");
    assert_eq!(decision.option_ids, vec!["policy-alt", "policy-new"]);

    // Wrong run_id or wrong decision_id -> not_found.
    let err_wrong_run = client
        .decide(
            Uuid::new_v4(),
            decision.decision_id,
            &DecisionResponse::Select {
                action: "select".into(),
                option_id: "policy-new".into(),
            },
        )
        .await
        .expect_err("wrong run must fail");
    assert_eq!(err_wrong_run.code(), "not_found");

    let err_wrong_dec = client
        .decide(
            adm.run_id,
            Uuid::new_v4(),
            &DecisionResponse::Select {
                action: "select".into(),
                option_id: "policy-new".into(),
            },
        )
        .await
        .expect_err("wrong decision_id must fail");
    assert_eq!(err_wrong_dec.code(), "not_found");

    // Option not in permitted list -> invalid_request.
    let err_bad_opt = client
        .decide(
            adm.run_id,
            decision.decision_id,
            &DecisionResponse::Select {
                action: "select".into(),
                option_id: "policy-old".into(),
            },
        )
        .await
        .expect_err("disallowed option must fail");
    assert_eq!(err_bad_opt.code(), "invalid_request");

    // Mutate the first source file on disk before answering to prove first pinned bytes are retained.
    std::fs::write(scope.join("old.md"), b"# Mutated After First Pin\n").unwrap();

    // First valid response resumes the exact same run.
    let receipt = client
        .decide(
            adm.run_id,
            decision.decision_id,
            &DecisionResponse::Select {
                action: "select".into(),
                option_id: "policy-new".into(),
            },
        )
        .await
        .unwrap()
        .data;
    assert_eq!(receipt.decision_id, decision.decision_id);
    assert_eq!(receipt.run_id, adm.run_id);
    assert_eq!(receipt.action, "select");
    assert!(!receipt.replayed);

    let final_snap = client.wait_for_run(adm.run_id).await.unwrap();
    assert_eq!(final_snap.run_id, adm.run_id);
    assert_eq!(final_snap.attempt_number, 1);
    assert_eq!(final_snap.state, RunState::Succeeded);
    let outcome = final_snap.outcome.as_ref().unwrap();
    assert_eq!(outcome.evidence.len(), 2);
    assert_eq!(
        outcome.evidence[0].sha256.as_deref(),
        Some(sha256_hex(&old_bytes).as_str()),
        "first pinned input must be retained unchanged"
    );
    assert_eq!(
        outcome.evidence[1].sha256.as_deref(),
        Some(sha256_hex(&new_bytes).as_str())
    );

    // Identical replay returns replayed=true without advancing cursor.
    let replay_receipt = client
        .decide(
            adm.run_id,
            decision.decision_id,
            &DecisionResponse::Select {
                action: "select".into(),
                option_id: "policy-new".into(),
            },
        )
        .await
        .unwrap()
        .data;
    assert!(replay_receipt.replayed);
    assert_eq!(replay_receipt.action, "select");
    let snap_after_replay = client.get_run(adm.run_id).await.unwrap().data;
    assert_eq!(snap_after_replay.cursor_seq, final_snap.cursor_seq);

    // Changed response returns decision_conflict (409).
    let err_conflict_opt = client
        .decide(
            adm.run_id,
            decision.decision_id,
            &DecisionResponse::Select {
                action: "select".into(),
                option_id: "policy-alt".into(),
            },
        )
        .await
        .expect_err("changed option must conflict");
    assert_eq!(err_conflict_opt.code(), "decision_conflict");

    let err_conflict_deny = client
        .decide(
            adm.run_id,
            decision.decision_id,
            &DecisionResponse::Deny {
                action: "deny".into(),
            },
        )
        .await
        .expect_err("deny after select must conflict");
    assert_eq!(err_conflict_deny.code(), "decision_conflict");

    svc.shutdown().await.unwrap();
}

#[tokio::test]
async fn decision_deny_no_options_and_revocation_after_offer() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("data");
    let scope = dir.path().join("scope");
    let (_old_bytes, _new_bytes) = setup_two_policy_docs(&scope);

    let svc = start_service(&root).await.unwrap();
    // Case A: Only 1 source registered -> no eligible options -> fails closed with input_unavailable.
    register_scoped_sources(&svc, "solo-proj", &scope, &[("only-one", "old.md")]);

    let client = ApiClient::connect(&root).await.unwrap();
    let solo = client
        .submit_task(
            "c32.solo:001",
            &Submit {
                project_id: "solo-proj".into(),
                goal: "Compare with no second option".into(),
                source_ids: vec!["only-one".into()],
            },
        )
        .await
        .unwrap()
        .data;
    let solo_snap = client.wait_for_run(solo.run_id).await.unwrap();
    assert_eq!(solo_snap.state, RunState::Failed);
    assert_eq!(
        solo_snap.outcome.as_ref().unwrap().reason.as_deref(),
        Some("input_unavailable")
    );
    assert!(solo_snap.outcome.as_ref().unwrap().report.is_none());

    // Case B: Revoke offered option after decision prompt, then deny and replay.
    register_scoped_sources(
        &svc,
        "policies",
        &scope,
        &[("policy-old", "old.md"), ("policy-new", "new.md")],
    );
    let adm = client
        .submit_task(
            "c32.deny:001",
            &Submit {
                project_id: "policies".into(),
                goal: "Revoke offered option then deny".into(),
                source_ids: vec!["policy-old".into()],
            },
        )
        .await
        .unwrap()
        .data;
    let waiting = client.wait_for_run(adm.run_id).await.unwrap();
    assert_eq!(waiting.state, RunState::WaitingForInput);
    let decision_id = waiting.decision.as_ref().unwrap().decision_id;

    // Revoke policy-new after it was offered.
    svc.store
        .revoke_fixture_source("policies", "policy-new")
        .unwrap();
    let err_revoked = client
        .decide(
            adm.run_id,
            decision_id,
            &DecisionResponse::Select {
                action: "select".into(),
                option_id: "policy-new".into(),
            },
        )
        .await
        .expect_err("selecting revoked option must fail with grant_revoked");
    assert_eq!(err_revoked.code(), "grant_revoked");

    // Run is still waiting; deny settles as failed(decision_denied).
    let deny_receipt = client
        .decide(
            adm.run_id,
            decision_id,
            &DecisionResponse::Deny {
                action: "deny".into(),
            },
        )
        .await
        .unwrap()
        .data;
    assert_eq!(deny_receipt.action, "deny");
    assert!(!deny_receipt.replayed);

    let denied_snap = client.get_run(adm.run_id).await.unwrap().data;
    assert_eq!(denied_snap.state, RunState::Failed);
    assert_eq!(
        denied_snap.outcome.as_ref().unwrap().reason.as_deref(),
        Some("decision_denied")
    );
    assert!(denied_snap.outcome.as_ref().unwrap().report.is_none());

    // Replay deny -> replayed=true; select -> decision_conflict.
    let deny_replay = client
        .decide(
            adm.run_id,
            decision_id,
            &DecisionResponse::Deny {
                action: "deny".into(),
            },
        )
        .await
        .unwrap()
        .data;
    assert!(deny_replay.replayed);
    assert_eq!(deny_replay.action, "deny");

    let conflict = client
        .decide(
            adm.run_id,
            decision_id,
            &DecisionResponse::Select {
                action: "select".into(),
                option_id: "policy-new".into(),
            },
        )
        .await
        .expect_err("select after deny must conflict");
    assert_eq!(conflict.code(), "decision_conflict");

    svc.shutdown().await.unwrap();
}

#[tokio::test]
async fn decision_expiry_stop_and_waiting_restart_with_controlled_clock() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("data");
    let scope = dir.path().join("scope");
    let (old_bytes, _new_bytes) = setup_two_policy_docs(&scope);

    let clock = Arc::new(ManualClock::new(
        Utc.with_ymd_and_hms(2026, 12, 16, 10, 0, 0).unwrap(),
    ));
    let metrics = || ListenerMetrics {
        clock: Some(clock.clone()),
        executor_config: ExecutorConfig {
            decision_ttl: ChronoDuration::seconds(60),
            hooks: None,
            ..Default::default()
        },
        ..Default::default()
    };

    let svc = start_service_with_metrics(&root, metrics()).await.unwrap();
    register_scoped_sources(
        &svc,
        "policies",
        &scope,
        &[("policy-old", "old.md"), ("policy-new", "new.md")],
    );
    let client = ApiClient::connect(&root).await.unwrap();

    // Case A: Live expiry under controlled clock.
    let exp_adm = client
        .submit_task(
            "c32.exp:001",
            &Submit {
                project_id: "policies".into(),
                goal: "Live expiry test".into(),
                source_ids: vec!["policy-old".into()],
            },
        )
        .await
        .unwrap()
        .data;
    let exp_wait = client.wait_for_run(exp_adm.run_id).await.unwrap();
    assert_eq!(exp_wait.state, RunState::WaitingForInput);
    let exp_dec_id = exp_wait.decision.as_ref().unwrap().decision_id;

    clock.advance(ChronoDuration::seconds(61));
    let err_exp = client
        .decide(
            exp_adm.run_id,
            exp_dec_id,
            &DecisionResponse::Select {
                action: "select".into(),
                option_id: "policy-new".into(),
            },
        )
        .await
        .expect_err("expired decision must return decision_closed");
    assert_eq!(err_exp.code(), "decision_closed");

    let exp_snap = client.get_run(exp_adm.run_id).await.unwrap().data;
    assert_eq!(exp_snap.state, RunState::Failed);
    assert_eq!(
        exp_snap.outcome.as_ref().unwrap().reason.as_deref(),
        Some("decision_expired")
    );
    assert_eq!(exp_snap.outcome.as_ref().unwrap().evidence.len(), 1);

    // Case B: Stop while waiting closes decision.
    let stop_adm = client
        .submit_task(
            "c32.stop:001",
            &Submit {
                project_id: "policies".into(),
                goal: "Stop while waiting".into(),
                source_ids: vec!["policy-old".into()],
            },
        )
        .await
        .unwrap()
        .data;
    let stop_wait = client.wait_for_run(stop_adm.run_id).await.unwrap();
    let stop_dec_id = stop_wait.decision.as_ref().unwrap().decision_id;
    let stopped = client.stop_run(stop_adm.run_id).await.unwrap().data;
    assert_eq!(stopped.state, RunState::Cancelled);
    let err_stopped = client
        .decide(
            stop_adm.run_id,
            stop_dec_id,
            &DecisionResponse::Select {
                action: "select".into(),
                option_id: "policy-new".into(),
            },
        )
        .await
        .expect_err("decision closed by Stop must return decision_closed");
    assert_eq!(err_stopped.code(), "decision_closed");

    // Case C: Restart while waiting (before expiry) retains first pinned input and resumes same run.
    let restart_adm = client
        .submit_task(
            "c32.restart:001",
            &Submit {
                project_id: "policies".into(),
                goal: "Waiting across restart".into(),
                source_ids: vec!["policy-old".into()],
            },
        )
        .await
        .unwrap()
        .data;
    let restart_wait = client.wait_for_run(restart_adm.run_id).await.unwrap();
    assert_eq!(restart_wait.state, RunState::WaitingForInput);
    let restart_dec_id = restart_wait.decision.as_ref().unwrap().decision_id;

    // Mutate old.md before restart to prove pinned bytes survive restart unchanged.
    std::fs::write(scope.join("old.md"), b"# Mutated Before Restart\n").unwrap();
    svc.shutdown().await.unwrap();

    let svc2 = start_service_with_metrics(&root, metrics()).await.unwrap();
    let client2 = ApiClient::connect(&root).await.unwrap();
    let still_waiting = client2.get_run(restart_adm.run_id).await.unwrap().data;
    assert_eq!(still_waiting.state, RunState::WaitingForInput);
    assert_eq!(
        still_waiting.decision.as_ref().unwrap().decision_id,
        restart_dec_id
    );

    let receipt = client2
        .decide(
            restart_adm.run_id,
            restart_dec_id,
            &DecisionResponse::Select {
                action: "select".into(),
                option_id: "policy-new".into(),
            },
        )
        .await
        .unwrap()
        .data;
    assert!(!receipt.replayed);

    let resumed = client2.wait_for_run(restart_adm.run_id).await.unwrap();
    assert_eq!(resumed.state, RunState::Succeeded);
    assert_eq!(
        resumed.outcome.as_ref().unwrap().evidence[0]
            .sha256
            .as_deref(),
        Some(sha256_hex(&old_bytes).as_str()),
        "first pinned input must survive waiting-run restart"
    );

    // Case D: Restart AFTER expiry settles waiting run during startup recovery.
    std::fs::write(scope.join("old.md"), &old_bytes).unwrap();
    let exp_restart_adm = client2
        .submit_task(
            "c32.exprestart:001",
            &Submit {
                project_id: "policies".into(),
                goal: "Expire during restart".into(),
                source_ids: vec!["policy-old".into()],
            },
        )
        .await
        .unwrap()
        .data;
    let exp_restart_wait = client2.wait_for_run(exp_restart_adm.run_id).await.unwrap();
    let exp_restart_dec_id = exp_restart_wait.decision.as_ref().unwrap().decision_id;
    svc2.shutdown().await.unwrap();

    clock.advance(ChronoDuration::seconds(120));
    let svc3 = start_service_with_metrics(&root, metrics()).await.unwrap();
    let client3 = ApiClient::connect(&root).await.unwrap();
    let recovered = client3.get_run(exp_restart_adm.run_id).await.unwrap().data;
    assert_eq!(recovered.state, RunState::Failed);
    assert_eq!(
        recovered.outcome.as_ref().unwrap().reason.as_deref(),
        Some("decision_expired")
    );
    let err_late = client3
        .decide(
            exp_restart_adm.run_id,
            exp_restart_dec_id,
            &DecisionResponse::Select {
                action: "select".into(),
                option_id: "policy-new".into(),
            },
        )
        .await
        .expect_err("late response after restart expiry must fail with decision_closed");
    assert_eq!(err_late.code(), "decision_closed");

    svc3.shutdown().await.unwrap();
}

// ---------------------------------------------------------------------------
// C3.3 — Independent verification and internal publication (`publication` gate)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn publication_verified_report_persists_checks_ownership_identity_and_receipt() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("data");
    let scope = dir.path().join("scope");
    let (_old_bytes, _new_bytes) = setup_two_policy_docs(&scope);

    let svc = start_service(&root).await.unwrap();
    register_scoped_sources(
        &svc,
        "policies",
        &scope,
        &[("policy-old", "old.md"), ("policy-new", "new.md")],
    );

    let client = ApiClient::connect(&root).await.unwrap();
    let adm = client
        .submit_task(
            "c33.pub.ok:001",
            &Submit {
                project_id: "policies".into(),
                goal: "Verify publication receipt and ownership".into(),
                source_ids: vec!["policy-old".into(), "policy-new".into()],
            },
        )
        .await
        .unwrap()
        .data;

    let snap = client.wait_for_run(adm.run_id).await.unwrap();
    assert_eq!(snap.state, RunState::Succeeded);
    let outcome = snap.outcome.as_ref().unwrap();
    let report_ref = outcome.report.as_ref().expect("verified report ref");
    assert_eq!(report_ref.kind.as_deref(), Some("report"));
    assert_eq!(outcome.checks.len(), 5);
    assert!(outcome.checks.iter().all(|c| c.status == "passed"));

    // Verify journal recorded receipt_committed + Windows ownership identity beyond digest.
    #[allow(clippy::type_complexity)]
    let (phase, target_id, expected_sha, vol, idx_hi, idx_lo): (
        String,
        Option<String>,
        Option<String>,
        Option<i64>,
        Option<i64>,
        Option<i64>,
    ) = svc
        .store
        .with_connection(|c| {
            Ok(c.query_row(
                "SELECT phase, target_id, expected_sha256,
                        target_volume_serial, target_file_index_high, target_file_index_low
                 FROM run_journal WHERE run_id = ?1",
                [adm.run_id.to_string()],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                    ))
                },
            )?)
        })
        .unwrap();
    assert_eq!(phase, "receipt_committed");
    assert_eq!(
        target_id.as_deref(),
        Some(report_ref.ref_id.to_string().as_str())
    );
    assert_eq!(expected_sha, report_ref.sha256);
    assert!(vol.is_some() && idx_hi.is_some() && idx_lo.is_some());

    // Verify run_artifacts row matches published bytes and digest.
    let (art_rel, art_sha): (String, String) = svc
        .store
        .with_connection(|c| {
            Ok(c.query_row(
                "SELECT storage_rel_path, sha256 FROM run_artifacts
                 WHERE run_id = ?1 AND ref_id = ?2",
                [adm.run_id.to_string(), report_ref.ref_id.to_string()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?)
        })
        .unwrap();
    let published_bytes = read_retained_blob(&root, &art_rel).unwrap();
    assert_eq!(sha256_hex(&published_bytes), art_sha);
    let md = std::str::from_utf8(&published_bytes).unwrap();
    assert!(md.contains("# Comparison Report"));
    assert!(md.contains("Verify publication receipt and ownership"));
    assert!(md.contains("## Citations"));

    svc.shutdown().await.unwrap();
}

struct TamperVerifyHook {
    tamper_digest: bool,
}

impl ExecutionHooks for TamperVerifyHook {
    fn before_verify(&self, _run_id: Uuid, staged: &mut StagedComparison) {
        if self.tamper_digest {
            staged.report_sha256 = "0".repeat(64);
        } else if let Some(first) = staged.citations.first_mut() {
            first.excerpt = "Fabricated non-existent excerpt".into();
        }
    }
}

#[tokio::test]
async fn publication_failed_verification_exposes_no_report_and_writes_no_artifact() {
    for tamper_digest in [false, true] {
        let dir = tempdir().unwrap();
        let root = dir.path().join("data");
        let scope = dir.path().join("scope");
        let (_old_bytes, _new_bytes) = setup_two_policy_docs(&scope);

        let metrics = ListenerMetrics {
            executor_config: ExecutorConfig {
                hooks: Some(Arc::new(TamperVerifyHook { tamper_digest })),
                ..Default::default()
            },
            ..Default::default()
        };
        let svc = start_service_with_metrics(&root, metrics).await.unwrap();
        register_scoped_sources(
            &svc,
            "policies",
            &scope,
            &[("policy-old", "old.md"), ("policy-new", "new.md")],
        );

        let client = ApiClient::connect(&root).await.unwrap();
        let adm = client
            .submit_task(
                "c33.failverify:001",
                &Submit {
                    project_id: "policies".into(),
                    goal: "Tampered verification check".into(),
                    source_ids: vec!["policy-old".into(), "policy-new".into()],
                },
            )
            .await
            .unwrap()
            .data;

        let snap = client.wait_for_run(adm.run_id).await.unwrap();
        assert_eq!(snap.state, RunState::Failed);
        let outcome = snap.outcome.as_ref().unwrap();
        assert_eq!(outcome.reason.as_deref(), Some("check_failed"));
        assert!(outcome.report.is_none());
        let expected_failed = if tamper_digest {
            "staged_digest_matches"
        } else {
            "citation_resolves"
        };
        assert_eq!(
            outcome
                .checks
                .iter()
                .find(|c| c.code == expected_failed)
                .unwrap()
                .status,
            "failed"
        );
        assert_eq!(outcome.evidence.len(), 2);

        let art_count: i64 = svc
            .store
            .with_connection(|c| {
                Ok(c.query_row("SELECT COUNT(*) FROM run_artifacts", [], |r| r.get(0))?)
            })
            .unwrap();
        assert_eq!(art_count, 0);
        let run_art_dir = root.join("artifacts").join(adm.run_id.to_string());
        if run_art_dir.exists() {
            assert_eq!(std::fs::read_dir(&run_art_dir).unwrap().count(), 0);
        }

        svc.shutdown().await.unwrap();
    }
}

struct PreExistingTargetHook {
    sentinel: Vec<u8>,
    captured_target: Mutex<Option<std::path::PathBuf>>,
}

impl ExecutionHooks for PreExistingTargetHook {
    fn before_publish(&self, _run_id: Uuid, target_path: &Path) {
        if let Some(parent) = target_path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(target_path, &self.sentinel).unwrap();
        *self.captured_target.lock().unwrap() = Some(target_path.to_path_buf());
    }
}

#[tokio::test]
async fn publication_no_replace_rejects_preexisting_target_and_blocks_retry() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("data");
    let scope = dir.path().join("scope");
    let (_old_bytes, _new_bytes) = setup_two_policy_docs(&scope);

    let sentinel = b"# Pre-existing unowned file\n".to_vec();
    let hook = Arc::new(PreExistingTargetHook {
        sentinel: sentinel.clone(),
        captured_target: Mutex::new(None),
    });
    let metrics = ListenerMetrics {
        executor_config: ExecutorConfig {
            hooks: Some(hook.clone()),
            ..Default::default()
        },
        ..Default::default()
    };
    let svc = start_service_with_metrics(&root, metrics).await.unwrap();
    register_scoped_sources(
        &svc,
        "policies",
        &scope,
        &[("policy-old", "old.md"), ("policy-new", "new.md")],
    );

    let client = ApiClient::connect(&root).await.unwrap();
    let adm = client
        .submit_task(
            "c33.noreplace:001",
            &Submit {
                project_id: "policies".into(),
                goal: "No-replace collision check".into(),
                source_ids: vec!["policy-old".into(), "policy-new".into()],
            },
        )
        .await
        .unwrap()
        .data;

    let snap = client.wait_for_run(adm.run_id).await.unwrap();
    assert_eq!(snap.state, RunState::Interrupted);
    let outcome = snap.outcome.as_ref().unwrap();
    assert!(outcome.reconciliation_required);
    assert_eq!(outcome.reason.as_deref(), Some("reconciliation_required"));
    assert!(outcome.report.is_none());

    // Pre-existing sentinel file was NOT overwritten.
    let target_path = hook.captured_target.lock().unwrap().clone().unwrap();
    assert_eq!(std::fs::read(&target_path).unwrap(), sentinel);

    // Zero artifacts exposed and retry is blocked with reconciliation_required.
    let art_count: i64 = svc
        .store
        .with_connection(|c| {
            Ok(c.query_row("SELECT COUNT(*) FROM run_artifacts", [], |r| r.get(0))?)
        })
        .unwrap();
    assert_eq!(art_count, 0);

    let retry_err = client
        .retry_run(adm.run_id, "c33.noreplace.retry:001")
        .await
        .expect_err("retry must be blocked when reconciliation_required");
    assert_eq!(retry_err.code(), "reconciliation_required");

    svc.shutdown().await.unwrap();
}

enum CutoffAction {
    StopBeforeReceipt,
    RevokeSourceBeforeReceipt(String, String),
    None,
}

struct CutoffHook {
    store: Mutex<Option<StateStore>>,
    profile_id: Mutex<Option<Uuid>>,
    action: CutoffAction,
    after_receipt_saw_succeeded: Mutex<bool>,
}

impl ExecutionHooks for CutoffHook {
    fn before_final_receipt(&self, run_id: Uuid) {
        let store = self.store.lock().unwrap().clone().unwrap();
        let profile_id = self.profile_id.lock().unwrap().unwrap();
        match &self.action {
            CutoffAction::StopBeforeReceipt => {
                let caller = CallerContext {
                    profile_id,
                    can_read_history: true,
                };
                store.stop_run(caller, run_id).unwrap();
            }
            CutoffAction::RevokeSourceBeforeReceipt(proj, src) => {
                store.revoke_fixture_source(proj, src).unwrap();
            }
            CutoffAction::None => {}
        }
    }

    fn after_final_receipt(&self, run_id: Uuid) {
        let store = self.store.lock().unwrap().clone().unwrap();
        let profile_id = self.profile_id.lock().unwrap().unwrap();
        let caller = CallerContext {
            profile_id,
            can_read_history: true,
        };
        if let Ok(snap) = store.get_run_snapshot(caller, run_id) {
            if snap.state == RunState::Succeeded {
                *self.after_receipt_saw_succeeded.lock().unwrap() = true;
            }
        }
    }
}

#[tokio::test]
async fn publication_live_stop_and_grant_revocation_on_both_sides_of_final_cutoff() {
    // 1. Stop BEFORE final receipt cutoff -> cancelled, no report exposed.
    {
        let dir = tempdir().unwrap();
        let root = dir.path().join("data");
        let scope = dir.path().join("scope");
        let (_old_bytes, _new_bytes) = setup_two_policy_docs(&scope);

        let hook = Arc::new(CutoffHook {
            store: Mutex::new(None),
            profile_id: Mutex::new(None),
            action: CutoffAction::StopBeforeReceipt,
            after_receipt_saw_succeeded: Mutex::new(false),
        });
        let svc = start_service_with_metrics(
            &root,
            ListenerMetrics {
                executor_config: ExecutorConfig {
                    hooks: Some(hook.clone()),
                    ..Default::default()
                },
                ..Default::default()
            },
        )
        .await
        .unwrap();
        *hook.store.lock().unwrap() = Some(svc.store.clone());
        *hook.profile_id.lock().unwrap() = Some(svc.profile_id);
        register_scoped_sources(
            &svc,
            "policies",
            &scope,
            &[("policy-old", "old.md"), ("policy-new", "new.md")],
        );

        let client = ApiClient::connect(&root).await.unwrap();
        let adm = client
            .submit_task(
                "c33.stopcut:001",
                &Submit {
                    project_id: "policies".into(),
                    goal: "Stop before receipt cutoff".into(),
                    source_ids: vec!["policy-old".into(), "policy-new".into()],
                },
            )
            .await
            .unwrap()
            .data;
        let snap = client.wait_for_run(adm.run_id).await.unwrap();
        assert_eq!(snap.state, RunState::Cancelled);
        assert!(snap.cancel_requested);
        let outcome = snap.outcome.as_ref().unwrap();
        assert_eq!(outcome.reason.as_deref(), Some("stop_requested"));
        assert!(outcome.report.is_none());
        let art_count: i64 = svc
            .store
            .with_connection(|c| {
                Ok(c.query_row("SELECT COUNT(*) FROM run_artifacts", [], |r| r.get(0))?)
            })
            .unwrap();
        assert_eq!(art_count, 0);
        svc.shutdown().await.unwrap();
    }

    // 2. Grant revoked BEFORE final receipt cutoff on decision-selected source -> failed(grant_revoked), no report.
    {
        let dir = tempdir().unwrap();
        let root = dir.path().join("data");
        let scope = dir.path().join("scope");
        let (_old_bytes, _new_bytes) = setup_two_policy_docs(&scope);

        let hook = Arc::new(CutoffHook {
            store: Mutex::new(None),
            profile_id: Mutex::new(None),
            action: CutoffAction::RevokeSourceBeforeReceipt("policies".into(), "policy-new".into()),
            after_receipt_saw_succeeded: Mutex::new(false),
        });
        let svc = start_service_with_metrics(
            &root,
            ListenerMetrics {
                executor_config: ExecutorConfig {
                    hooks: Some(hook.clone()),
                    ..Default::default()
                },
                ..Default::default()
            },
        )
        .await
        .unwrap();
        *hook.store.lock().unwrap() = Some(svc.store.clone());
        *hook.profile_id.lock().unwrap() = Some(svc.profile_id);
        register_scoped_sources(
            &svc,
            "policies",
            &scope,
            &[("policy-old", "old.md"), ("policy-new", "new.md")],
        );

        let client = ApiClient::connect(&root).await.unwrap();
        let adm = client
            .submit_task(
                "c33.grantcut:001",
                &Submit {
                    project_id: "policies".into(),
                    goal: "Revoke decision-selected source before receipt cutoff".into(),
                    source_ids: vec!["policy-old".into()],
                },
            )
            .await
            .unwrap()
            .data;
        let waiting = client.wait_for_run(adm.run_id).await.unwrap();
        let dec_id = waiting.decision.as_ref().unwrap().decision_id;
        client
            .decide(
                adm.run_id,
                dec_id,
                &DecisionResponse::Select {
                    action: "select".into(),
                    option_id: "policy-new".into(),
                },
            )
            .await
            .unwrap();

        let snap = client.wait_for_run(adm.run_id).await.unwrap();
        assert_eq!(snap.state, RunState::Failed);
        let outcome = snap.outcome.as_ref().unwrap();
        assert_eq!(outcome.reason.as_deref(), Some("grant_revoked"));
        assert!(outcome.report.is_none());
        let art_count: i64 = svc
            .store
            .with_connection(|c| {
                Ok(c.query_row("SELECT COUNT(*) FROM run_artifacts", [], |r| r.get(0))?)
            })
            .unwrap();
        assert_eq!(art_count, 0);
        svc.shutdown().await.unwrap();
    }

    // 3. Stop and grant revocation AFTER final receipt cutoff -> succeeded stands, Stop returns already_terminal.
    {
        let dir = tempdir().unwrap();
        let root = dir.path().join("data");
        let scope = dir.path().join("scope");
        let (_old_bytes, _new_bytes) = setup_two_policy_docs(&scope);

        let hook = Arc::new(CutoffHook {
            store: Mutex::new(None),
            profile_id: Mutex::new(None),
            action: CutoffAction::None,
            after_receipt_saw_succeeded: Mutex::new(false),
        });
        let svc = start_service_with_metrics(
            &root,
            ListenerMetrics {
                executor_config: ExecutorConfig {
                    hooks: Some(hook.clone()),
                    ..Default::default()
                },
                ..Default::default()
            },
        )
        .await
        .unwrap();
        *hook.store.lock().unwrap() = Some(svc.store.clone());
        *hook.profile_id.lock().unwrap() = Some(svc.profile_id);
        register_scoped_sources(
            &svc,
            "policies",
            &scope,
            &[("policy-old", "old.md"), ("policy-new", "new.md")],
        );

        let client = ApiClient::connect(&root).await.unwrap();
        let adm = client
            .submit_task(
                "c33.aftercut:001",
                &Submit {
                    project_id: "policies".into(),
                    goal: "After receipt cutoff".into(),
                    source_ids: vec!["policy-old".into(), "policy-new".into()],
                },
            )
            .await
            .unwrap()
            .data;
        let snap = client.wait_for_run(adm.run_id).await.unwrap();
        assert_eq!(snap.state, RunState::Succeeded);
        assert!(snap.outcome.as_ref().unwrap().report.is_some());

        // Stop after receipt wins -> already_terminal with succeeded snapshot.
        let stop_err = client
            .stop_run(adm.run_id)
            .await
            .expect_err("stop after succeeded must return already_terminal");
        assert_eq!(stop_err.code(), "already_terminal");

        // Revoking grant after receipt does not alter committed succeeded outcome.
        svc.store
            .revoke_fixture_source("policies", "policy-old")
            .unwrap();
        let snap_after = client.get_run(adm.run_id).await.unwrap().data;
        assert_eq!(snap_after.state, RunState::Succeeded);
        assert!(snap_after.outcome.as_ref().unwrap().report.is_some());

        svc.shutdown().await.unwrap();
    }
}

// ---------------------------------------------------------------------------
// C3.4 — Exact reopening through API and CLI (unfiltered comparison_workflow)
// ---------------------------------------------------------------------------

fn build_apollo_cli() -> PathBuf {
    let build = std::process::Command::new(env!("CARGO"))
        .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
        .args([
            "build",
            "--locked",
            "-p",
            "apollo-cli",
            "--bin",
            "apollo-runner",
            "--message-format=json",
        ])
        .output()
        .expect("spawn cargo build for apollo CLI");
    assert!(
        build.status.success(),
        "build apollo CLI failed: {}\n{}",
        String::from_utf8_lossy(&build.stderr),
        String::from_utf8_lossy(&build.stdout)
    );
    build
        .stdout
        .split(|byte| *byte == b'\n')
        .filter_map(|line| serde_json::from_slice::<serde_json::Value>(line).ok())
        .filter(|message| {
            message["reason"] == "compiler-artifact" && message["target"]["name"] == "apollo-runner"
        })
        .find_map(|message| message["executable"].as_str().map(PathBuf::from))
        .expect("Cargo did not report the apollo executable")
}

async fn run_apollo_cli(exe: &Path, root: &Path, args: &[&str]) -> std::process::Output {
    let mut command = Command::new(exe);
    command
        .arg("--data-dir")
        .arg(root)
        .args(args)
        .kill_on_drop(true);
    tokio::time::timeout(Duration::from_secs(15), command.output())
        .await
        .expect("apollo CLI timed out")
        .expect("apollo CLI spawn")
}

#[tokio::test]
async fn c34_cli_decide_artifact_evidence_exact_reopen_after_source_change_and_restart() {
    let exe = build_apollo_cli();
    let dir = tempdir().unwrap();
    let root = dir.path().join("data");
    let scope = dir.path().join("scope");
    let (old_bytes, new_bytes) = setup_two_policy_docs(&scope);

    let svc = start_service(&root).await.unwrap();
    let bearer_token_1 = svc.bearer_token.clone();
    register_scoped_sources(
        &svc,
        "policies",
        &scope,
        &[("policy-old", "old.md"), ("policy-new", "new.md")],
    );

    // 1. Submit 1-source task via CLI -> wait exits 6 with waiting_for_input.
    let submit = run_apollo_cli(
        &exe,
        &root,
        &[
            "submit",
            "--project",
            "policies",
            "--goal",
            "C3.4 CLI end-to-end comparison",
            "--source",
            "policy-old",
            "--key",
            "c34.cli:001",
        ],
    )
    .await;
    assert_eq!(
        submit.status.code(),
        Some(0),
        "submit stderr={}",
        String::from_utf8_lossy(&submit.stderr)
    );
    let run_id: Uuid = serde_json::from_slice::<serde_json::Value>(&submit.stdout).unwrap()["data"]
        ["run_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();

    let wait1 = run_apollo_cli(&exe, &root, &["wait", &run_id.to_string()]).await;
    assert_eq!(
        wait1.status.code(),
        Some(6),
        "wait must exit 6 for decision"
    );
    let wait1_json: serde_json::Value = serde_json::from_slice(&wait1.stdout).unwrap();
    let decision_id: Uuid = wait1_json["data"]["decision"]["decision_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();

    // Missing --option/--deny -> exit 2.
    let bad_decide = run_apollo_cli(
        &exe,
        &root,
        &["decide", &run_id.to_string(), &decision_id.to_string()],
    )
    .await;
    assert_eq!(bad_decide.status.code(), Some(2));

    // 2. Answer decision via CLI `apollo decide RUN DECISION --option policy-new`.
    let decide = run_apollo_cli(
        &exe,
        &root,
        &[
            "decide",
            &run_id.to_string(),
            &decision_id.to_string(),
            "--option",
            "policy-new",
        ],
    )
    .await;
    assert_eq!(
        decide.status.code(),
        Some(0),
        "decide stderr={}",
        String::from_utf8_lossy(&decide.stderr)
    );
    let decide_json: serde_json::Value = serde_json::from_slice(&decide.stdout).unwrap();
    assert_eq!(decide_json["data"]["action"], "select");
    assert_eq!(decide_json["data"]["replayed"], false);

    // 3. Wait for completion -> exit 0 with succeeded report & evidence refs.
    let wait2 = run_apollo_cli(&exe, &root, &["wait", &run_id.to_string()]).await;
    assert_eq!(wait2.status.code(), Some(0));
    let wait2_json: serde_json::Value = serde_json::from_slice(&wait2.stdout).unwrap();
    let report_ref_id: Uuid = wait2_json["data"]["outcome"]["report"]["ref_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let report_sha = wait2_json["data"]["outcome"]["report"]["sha256"]
        .as_str()
        .unwrap()
        .to_string();
    let ev0_ref_id: Uuid = wait2_json["data"]["outcome"]["evidence"][0]["ref_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let ev1_ref_id: Uuid = wait2_json["data"]["outcome"]["evidence"][1]["ref_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();

    // 4. Modify and delete both original source files, then restart the service.
    std::fs::write(scope.join("old.md"), b"# COMPLETELY DIFFERENT OLD\n").unwrap();
    std::fs::remove_file(scope.join("new.md")).unwrap();
    svc.shutdown().await.unwrap();

    let svc2 = start_service(&root).await.unwrap();
    let bearer_token_2 = svc2.bearer_token.clone();

    // 5. Reopen exact report and both evidence snapshots via CLI after restart.
    let art_out = run_apollo_cli(
        &exe,
        &root,
        &["artifact", &run_id.to_string(), &report_ref_id.to_string()],
    )
    .await;
    assert_eq!(
        art_out.status.code(),
        Some(0),
        "artifact stderr={}",
        String::from_utf8_lossy(&art_out.stderr)
    );
    let art_json: serde_json::Value = serde_json::from_slice(&art_out.stdout).unwrap();
    assert_eq!(art_json["data"]["run_id"], run_id.to_string());
    assert_eq!(art_json["data"]["ref_id"], report_ref_id.to_string());
    assert_eq!(art_json["data"]["sha256"], report_sha);
    assert_eq!(
        art_json["data"]["media_type"],
        "text/markdown; charset=utf-8"
    );
    assert_eq!(art_json["data"]["encoding"], "base64");
    let decoded_report = base64::engine::general_purpose::STANDARD
        .decode(art_json["data"]["bytes"].as_str().unwrap())
        .unwrap();
    assert_eq!(sha256_hex(&decoded_report), report_sha);
    let report_md = std::str::from_utf8(&decoded_report).unwrap();
    assert!(report_md.contains("# Comparison Report"));
    assert!(report_md.contains("C3.4 CLI end-to-end comparison"));

    let ev0_out = run_apollo_cli(
        &exe,
        &root,
        &["evidence", &run_id.to_string(), &ev0_ref_id.to_string()],
    )
    .await;
    assert_eq!(ev0_out.status.code(), Some(0));
    let ev0_json: serde_json::Value = serde_json::from_slice(&ev0_out.stdout).unwrap();
    let ev0_bytes = base64::engine::general_purpose::STANDARD
        .decode(ev0_json["data"]["bytes"].as_str().unwrap())
        .unwrap();
    assert_eq!(ev0_bytes, old_bytes);
    assert_eq!(ev0_json["data"]["sha256"], sha256_hex(&old_bytes));

    let ev1_out = run_apollo_cli(
        &exe,
        &root,
        &["evidence", &run_id.to_string(), &ev1_ref_id.to_string()],
    )
    .await;
    assert_eq!(ev1_out.status.code(), Some(0));
    let ev1_json: serde_json::Value = serde_json::from_slice(&ev1_out.stdout).unwrap();
    let ev1_bytes = base64::engine::general_purpose::STANDARD
        .decode(ev1_json["data"]["bytes"].as_str().unwrap())
        .unwrap();
    assert_eq!(ev1_bytes, new_bytes);
    assert_eq!(ev1_json["data"]["sha256"], sha256_hex(&new_bytes));

    // 6. Wrong-run references must return not_found (exit 5).
    let wrong_run = Uuid::new_v4();
    let wrong_art = run_apollo_cli(
        &exe,
        &root,
        &[
            "artifact",
            &wrong_run.to_string(),
            &report_ref_id.to_string(),
        ],
    )
    .await;
    assert_eq!(wrong_art.status.code(), Some(5));
    assert!(String::from_utf8_lossy(&wrong_art.stderr).contains("not_found"));

    let wrong_ev = run_apollo_cli(
        &exe,
        &root,
        &["evidence", &wrong_run.to_string(), &ev0_ref_id.to_string()],
    )
    .await;
    assert_eq!(wrong_ev.status.code(), Some(5));
    assert!(String::from_utf8_lossy(&wrong_ev.stderr).contains("not_found"));

    // 7. Missing retained bytes must return evidence_unavailable (exit 5) with NO fallback to
    //    the modified current source file on disk.
    let ev0_blob = root
        .join("evidence")
        .join(run_id.to_string())
        .join(format!("{ev0_ref_id}.md"));
    std::fs::remove_file(&ev0_blob).unwrap();
    let missing_ev = run_apollo_cli(
        &exe,
        &root,
        &["evidence", &run_id.to_string(), &ev0_ref_id.to_string()],
    )
    .await;
    assert_eq!(missing_ev.status.code(), Some(5));
    let missing_stderr = String::from_utf8_lossy(&missing_ev.stderr);
    assert!(missing_stderr.contains("evidence_unavailable"));
    assert!(!missing_stderr.contains(&bearer_token_1));
    assert!(!missing_stderr.contains(&bearer_token_2));

    // 8. Revoked grant blocks both artifact and evidence reads (exit 4, grant_revoked)
    //    without leaking credentials.
    svc2.store
        .revoke_fixture_source("policies", "policy-new")
        .unwrap();
    let rev_art = run_apollo_cli(
        &exe,
        &root,
        &["artifact", &run_id.to_string(), &report_ref_id.to_string()],
    )
    .await;
    assert_eq!(rev_art.status.code(), Some(4));
    let rev_art_stderr = String::from_utf8_lossy(&rev_art.stderr);
    assert!(rev_art_stderr.contains("grant_revoked"));
    assert!(!rev_art_stderr.contains(&bearer_token_2));

    let rev_ev1 = run_apollo_cli(
        &exe,
        &root,
        &["evidence", &run_id.to_string(), &ev1_ref_id.to_string()],
    )
    .await;
    assert_eq!(rev_ev1.status.code(), Some(4));
    assert!(String::from_utf8_lossy(&rev_ev1.stderr).contains("grant_revoked"));

    svc2.shutdown().await.unwrap();
}

#[tokio::test]
async fn c34_decide_preserves_no_resend_on_transport_loss_and_explicit_replay_resolves() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("data");
    let scope = dir.path().join("scope");
    let (_old_bytes, _new_bytes) = setup_two_policy_docs(&scope);

    let post_decision_counter = Arc::new(AtomicUsize::new(0));
    let fault = Arc::new(MutationFaultControl::new(
        MutationFaultKind::DropAfterCommit,
    ));
    fault.disarm();
    let svc = start_service_with_metrics(
        &root,
        ListenerMetrics {
            fixture_hooks: FixtureHooks {
                post_decision_counter: Some(Arc::clone(&post_decision_counter)),
                mutation_fault: Some(Arc::clone(&fault)),
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .await
    .unwrap();
    register_scoped_sources(
        &svc,
        "policies",
        &scope,
        &[("policy-old", "old.md"), ("policy-new", "new.md")],
    );

    let client = ApiClient::connect(&root).await.unwrap();
    let adm = client
        .submit_task(
            "c34.noresend:001",
            &Submit {
                project_id: "policies".into(),
                goal: "Decide transport loss test".into(),
                source_ids: vec!["policy-old".into()],
            },
        )
        .await
        .unwrap()
        .data;
    let waiting = client.wait_for_run(adm.run_id).await.unwrap();
    let dec_id = waiting.decision.as_ref().unwrap().decision_id;

    // Arm DropAfterCommit for decide: commit succeeds on server, connection drops before reply.
    fault.arm();
    let err = client
        .decide(
            adm.run_id,
            dec_id,
            &DecisionResponse::Select {
                action: "select".into(),
                option_id: "policy-new".into(),
            },
        )
        .await
        .expect_err("lost decide reply must return transport_interrupted");
    assert_eq!(err.code(), "transport_interrupted");
    assert_eq!(
        post_decision_counter.load(Ordering::SeqCst),
        1,
        "client must NEVER automatically resend decide mutation"
    );

    // Explicit caller replay returns replayed=true and run completes.
    let replay = client
        .decide(
            adm.run_id,
            dec_id,
            &DecisionResponse::Select {
                action: "select".into(),
                option_id: "policy-new".into(),
            },
        )
        .await
        .unwrap()
        .data;
    assert!(replay.replayed);
    assert_eq!(replay.action, "select");
    let snap = client.wait_for_run(adm.run_id).await.unwrap();
    assert_eq!(snap.state, RunState::Succeeded);

    svc.shutdown().await.unwrap();
}

// ---------------------------------------------------------------------------
// C3 Remediation Regressions (comparison claims, live destination attestation,
// and startup PublishedOwned re-attestation)
// ---------------------------------------------------------------------------

struct RehashFalseClaimHook {
    tamper_summary: bool,
}

impl ExecutionHooks for RehashFalseClaimHook {
    fn before_verify(&self, _run_id: Uuid, staged: &mut StagedComparison) {
        let md = std::str::from_utf8(&staged.report_bytes).unwrap();
        let mutated = if self.tamper_summary {
            md.replace("- Shared lines: 1", "- Shared lines: 999")
                .replace("- Shared lines: 2", "- Shared lines: 999")
        } else {
            md.replace("+ [L3] Retention: 90 days", "+ [L3] Fabricated policy line")
        };
        assert_ne!(mutated, md, "hook must actually mutate the staged report");
        staged.report_bytes = mutated.into_bytes();
        staged.report_sha256 = sha256_hex(&staged.report_bytes);
        if self.tamper_summary {
            staged.summary.shared_lines = 999;
        }
    }
}

#[tokio::test]
async fn publication_rehashed_false_summary_or_diff_fails_verification_without_report() {
    for tamper_summary in [true, false] {
        let dir = tempdir().unwrap();
        let root = dir.path().join("data");
        let scope = dir.path().join("scope");
        let (_old_bytes, _new_bytes) = setup_two_policy_docs(&scope);

        let svc = start_service_with_metrics(
            &root,
            ListenerMetrics {
                executor_config: ExecutorConfig {
                    hooks: Some(Arc::new(RehashFalseClaimHook { tamper_summary })),
                    ..Default::default()
                },
                ..Default::default()
            },
        )
        .await
        .unwrap();
        register_scoped_sources(
            &svc,
            "policies",
            &scope,
            &[("policy-old", "old.md"), ("policy-new", "new.md")],
        );

        let client = ApiClient::connect(&root).await.unwrap();
        let adm = client
            .submit_task(
                "c3.rem.claims:001",
                &Submit {
                    project_id: "policies".into(),
                    goal: "Reject rehashed false comparison claims".into(),
                    source_ids: vec!["policy-old".into(), "policy-new".into()],
                },
            )
            .await
            .unwrap()
            .data;

        let snap = client.wait_for_run(adm.run_id).await.unwrap();
        assert_eq!(snap.state, RunState::Failed);
        let outcome = snap.outcome.as_ref().unwrap();
        assert_eq!(outcome.reason.as_deref(), Some("check_failed"));
        assert!(outcome.report.is_none());
        assert_eq!(
            outcome
                .checks
                .iter()
                .find(|c| c.code == "comparison_claims_valid")
                .unwrap()
                .status,
            "failed"
        );
        assert_eq!(
            outcome
                .checks
                .iter()
                .find(|c| c.code == "staged_digest_matches")
                .unwrap()
                .status,
            "passed"
        );
        let art_count: i64 = svc
            .store
            .with_connection(|c| {
                Ok(c.query_row("SELECT COUNT(*) FROM run_artifacts", [], |r| r.get(0))?)
            })
            .unwrap();
        assert_eq!(art_count, 0);

        svc.shutdown().await.unwrap();
    }
}

struct TamperPublishedDestinationHook {
    target_path: Mutex<Option<PathBuf>>,
}

impl ExecutionHooks for TamperPublishedDestinationHook {
    fn before_publish(&self, _run_id: Uuid, target_path: &Path) {
        *self.target_path.lock().unwrap() = Some(target_path.to_path_buf());
    }

    fn before_final_receipt(&self, _run_id: Uuid) {
        let path = self.target_path.lock().unwrap().clone().unwrap();
        std::fs::write(
            &path,
            b"# Tampered destination bytes after ownership record\n",
        )
        .unwrap();
    }
}

#[tokio::test]
async fn publication_destination_tampered_before_final_receipt_quarantines_and_blocks_success() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("data");
    let scope = dir.path().join("scope");
    let (_old_bytes, _new_bytes) = setup_two_policy_docs(&scope);

    let hook = Arc::new(TamperPublishedDestinationHook {
        target_path: Mutex::new(None),
    });
    let svc = start_service_with_metrics(
        &root,
        ListenerMetrics {
            executor_config: ExecutorConfig {
                hooks: Some(hook.clone()),
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .await
    .unwrap();
    register_scoped_sources(
        &svc,
        "policies",
        &scope,
        &[("policy-old", "old.md"), ("policy-new", "new.md")],
    );

    let client = ApiClient::connect(&root).await.unwrap();
    let adm = client
        .submit_task(
            "c3.rem.tamper:001",
            &Submit {
                project_id: "policies".into(),
                goal: "Detect destination tampering before final receipt".into(),
                source_ids: vec!["policy-old".into(), "policy-new".into()],
            },
        )
        .await
        .unwrap()
        .data;

    let snap = client.wait_for_run(adm.run_id).await.unwrap();
    assert_eq!(snap.state, RunState::Interrupted);
    let outcome = snap.outcome.as_ref().unwrap();
    assert!(outcome.reconciliation_required);
    assert_eq!(outcome.reason.as_deref(), Some("reconciliation_required"));
    assert!(outcome.report.is_none());

    // Journal downgraded to ambiguous, zero artifacts exposed, API denies access, retry blocked.
    let (phase, target_id): (String, Option<String>) = svc
        .store
        .with_connection(|c| {
            Ok(c.query_row(
                "SELECT phase, target_id FROM run_journal WHERE run_id = ?1",
                [adm.run_id.to_string()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?)
        })
        .unwrap();
    assert_eq!(phase, "ambiguous");

    let art_count: i64 = svc
        .store
        .with_connection(|c| {
            Ok(c.query_row("SELECT COUNT(*) FROM run_artifacts", [], |r| r.get(0))?)
        })
        .unwrap();
    assert_eq!(art_count, 0);

    let ref_id: Uuid = target_id.unwrap().parse().unwrap();
    let art_err = client
        .get_artifact(adm.run_id, ref_id)
        .await
        .expect_err("quarantined destination must not be accessible");
    assert_eq!(art_err.code(), "not_found");

    let retry_err = client
        .retry_run(adm.run_id, "c3.rem.tamper.retry:001")
        .await
        .expect_err("retry must be blocked when destination proof is lost");
    assert_eq!(retry_err.code(), "reconciliation_required");

    svc.shutdown().await.unwrap();
}

#[tokio::test]
async fn publication_startup_recovery_rejects_published_owned_when_destination_proof_lost() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("data");

    let svc1 = start_service(&root).await.unwrap();
    svc1.store.register_fixture_project("policies").unwrap();
    svc1.store
        .register_fixture_source("policies", "policy-old", None)
        .unwrap();
    svc1.store
        .register_fixture_source("policies", "policy-new", None)
        .unwrap();

    let client1 = ApiClient::connect(&root).await.unwrap();
    let adm = client1
        .submit_task(
            "c3.rem.rec:001",
            &Submit {
                project_id: "policies".into(),
                goal: "Startup recovery must re-attest PublishedOwned destination".into(),
                source_ids: vec!["policy-old".into(), "policy-new".into()],
            },
        )
        .await
        .unwrap()
        .data;

    svc1.store
        .transition_run(
            adm.run_id,
            RunState::Running,
            EventKind::StateChanged,
            None,
            None,
        )
        .unwrap();
    svc1.store
        .transition_run(
            adm.run_id,
            RunState::Verifying,
            EventKind::StateChanged,
            None,
            None,
        )
        .unwrap();

    let report_bytes = b"# Valid Report\n";
    let report_sha = sha256_hex(report_bytes);
    let target_ref_id = Uuid::new_v4();
    let rel_path = format!("artifacts/{}/{target_ref_id}.md", adm.run_id);
    let full_path = root
        .join("artifacts")
        .join(adm.run_id.to_string())
        .join(format!("{target_ref_id}.md"));
    let ev = EvidenceRef {
        ref_id: Uuid::new_v4(),
        sha256: Some("a".repeat(64)),
        kind: Some("source_snapshot".into()),
    };
    let checks = vec![Check {
        code: "citation_resolves".into(),
        status: "passed".into(),
        evidence: vec![ev.clone()],
        extra: Default::default(),
    }];
    svc1.store
        .record_publication_intent(
            adm.run_id,
            target_ref_id,
            &rel_path,
            &report_sha,
            &checks,
            &[ev],
            None,
        )
        .unwrap();
    let identity =
        publish_report_no_replace(&root, adm.run_id, target_ref_id, &full_path, report_bytes)
            .unwrap();
    svc1.store
        .record_published_ownership(adm.run_id, identity)
        .unwrap();
    svc1.shutdown().await.unwrap();

    // Mutate destination bytes while service is down so stored PublishedOwned no longer matches.
    std::fs::write(&full_path, b"# Corrupted while offline\n").unwrap();

    let svc2 = start_service(&root).await.unwrap();
    let client2 = ApiClient::connect(&root).await.unwrap();
    let recovered = client2.get_run(adm.run_id).await.unwrap().data;
    assert_eq!(recovered.state, RunState::Interrupted);
    let outcome = recovered.outcome.as_ref().unwrap();
    assert!(outcome.reconciliation_required);
    assert_eq!(outcome.reason.as_deref(), Some("reconciliation_required"));
    assert!(outcome.report.is_none());

    let art_err = client2
        .get_artifact(adm.run_id, target_ref_id)
        .await
        .expect_err("corrupted destination must remain quarantined");
    assert_eq!(art_err.code(), "not_found");

    let retry_err = client2
        .retry_run(adm.run_id, "c3.rem.rec.retry:001")
        .await
        .expect_err("retry must be blocked after ambiguous startup recovery");
    assert_eq!(retry_err.code(), "reconciliation_required");

    svc2.shutdown().await.unwrap();
}
