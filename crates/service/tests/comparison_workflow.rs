#![cfg(windows)]

use std::sync::Arc;

use apollo_client::ApiClient;
use apollo_core::sources::sha256_hex;
use apollo_core::wire::{DecisionResponse, RunState, Submit, TerminalOutcomeState};
use apollo_service::bootstrap::{
    start_service, start_service_with_metrics, ListenerMetrics, RunningService,
};
use apollo_service::executor::ExecutorConfig;
use apollo_service::runtime::ManualClock;
use chrono::{Duration as ChronoDuration, TimeZone, Utc};
use tempfile::tempdir;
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
