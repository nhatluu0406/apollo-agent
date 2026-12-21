//! D1.0a shared run-summary reads: paging, filters, isolation, revocation, lineage.

use std::path::{Path, PathBuf};
use std::time::Duration;

use apollo_client::ApiClient;
use apollo_core::admission::CallerContext;
use apollo_core::comparison::ValidatedDecisionResponse;
use apollo_core::runs::EventKind;
use apollo_core::wire::{
    ArtifactRef, Check, DecisionPrompt, EvidenceRef, Outcome, RunState, Submit,
    TerminalOutcomeState,
};
use apollo_service::bootstrap::{start_service, RunningService};
use apollo_service::store::{RunSummaryListFilter, DEFAULT_RUN_SUMMARY_LIMIT};
use chrono::Duration as ChronoDuration;
use rusqlite::{params, Connection};
use tempfile::TempDir;
use tokio::process::Command;
use uuid::Uuid;

fn test_profile_dir(name: &str) -> (TempDir, PathBuf) {
    let dir = tempfile::Builder::new()
        .prefix(&format!("apollo-d10a-{name}-"))
        .tempdir()
        .expect("tempdir");
    let root = dir.path().join("data");
    (dir, root)
}

async fn shutdown_with_deadline(service: RunningService) {
    tokio::time::timeout(Duration::from_secs(10), service.shutdown())
        .await
        .expect("shutdown timeout")
        .expect("shutdown failed");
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

fn sample_submit() -> Submit {
    Submit {
        project_id: "policies".into(),
        goal: "Compare policy revisions.".into(),
        source_ids: vec!["policy-old".into(), "policy-new".into()],
    }
}

fn one_source_submit() -> Submit {
    Submit {
        project_id: "policies".into(),
        goal: "Need a second source.".into(),
        source_ids: vec!["policy-old".into()],
    }
}

fn sample_succeeded_outcome() -> Outcome {
    let ev = EvidenceRef {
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
            evidence: vec![ev.clone()],
            extra: Default::default(),
        }],
        report: Some(ArtifactRef {
            ref_id: Uuid::new_v4(),
            sha256: Some("b".repeat(64)),
            kind: Some("report".into()),
        }),
        evidence: vec![ev],
        reconciliation_required: false,
        extra: Default::default(),
    }
}

fn policy_new_only_submit() -> Submit {
    Submit {
        project_id: "policies".into(),
        goal: "Need a second source.".into(),
        source_ids: vec!["policy-new".into()],
    }
}

fn caller(svc: &RunningService) -> CallerContext {
    CallerContext {
        profile_id: svc.profile_id,
        can_read_history: true,
    }
}

fn set_updated_at(root: &Path, run_id: Uuid, updated_at: &str) {
    let conn = Connection::open(root.join("state.sqlite")).expect("open db");
    conn.execute(
        "UPDATE runs SET updated_at = ?1 WHERE run_id = ?2",
        params![updated_at, run_id.to_string()],
    )
    .expect("set updated_at");
}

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
        .expect("spawn cargo build");
    assert!(
        build.status.success(),
        "build apollo failed: {}\n{}",
        String::from_utf8_lossy(&build.stderr),
        String::from_utf8_lossy(&build.stdout)
    );
    build
        .stdout
        .split(|b| *b == b'\n')
        .filter_map(|line| serde_json::from_slice::<serde_json::Value>(line).ok())
        .filter(|m| m["reason"] == "compiler-artifact" && m["target"]["name"] == "apollo-runner")
        .find_map(|m| m["executable"].as_str().map(PathBuf::from))
        .expect("apollo executable")
}

async fn apollo(exe: &Path, root: &Path, args: &[&str]) -> std::process::Output {
    let mut command = Command::new(exe);
    command
        .arg("--data-dir")
        .arg(root)
        .args(args)
        .kill_on_drop(true);
    tokio::time::timeout(Duration::from_secs(20), command.output())
        .await
        .expect("apollo timeout")
        .expect("apollo spawn")
}

#[tokio::test]
async fn empty_list_and_capabilities_and_cli_parity() {
    let exe = build_apollo_cli();
    let (_tmp, root) = test_profile_dir("empty");
    let svc = start_service(&root).await.expect("start");
    register_default_grants(&svc);
    let client = ApiClient::connect(&root).await.expect("connect");

    let caps = client
        .capabilities(client.negotiated_version())
        .await
        .expect("capabilities");
    assert_eq!(caps.data.features.get("run_summaries"), Some(&true));

    let page = client.list_run_summaries("").await.expect("list");
    assert!(page.data.items.is_empty());
    assert!(!page.data.has_more);
    assert!(page.data.next_cursor.is_none());

    let cli = apollo(&exe, &root, &["run", "list"]).await;
    assert!(
        cli.status.success(),
        "{}",
        String::from_utf8_lossy(&cli.stderr)
    );
    let cli_page: apollo_core::wire::RunSummaryPageEnvelope =
        serde_json::from_slice(&cli.stdout).expect("cli json");
    assert!(cli_page.data.items.is_empty());

    shutdown_with_deadline(svc).await;
}

#[tokio::test]
async fn cross_profile_isolation() {
    let (_a_tmp, a_root) = test_profile_dir("prof-a");
    let (_b_tmp, b_root) = test_profile_dir("prof-b");
    let a = start_service(&a_root).await.expect("a");
    let b = start_service(&b_root).await.expect("b");
    register_default_grants(&a);
    register_default_grants(&b);

    let a_client = ApiClient::connect(&a_root).await.expect("a client");
    let b_client = ApiClient::connect(&b_root).await.expect("b client");
    let admitted = a_client
        .submit_task("d10a.iso.001", &sample_submit())
        .await
        .expect("submit a")
        .data;
    let foreign = admitted.run_id;

    let err = b_client
        .get_run_summary(foreign)
        .await
        .expect_err("foreign");
    assert_eq!(err.code(), "not_found", "{err:?}");

    let page = b_client.list_run_summaries("").await.expect("b list");
    assert!(page.data.items.iter().all(|item| item.run_id != foreign));

    shutdown_with_deadline(a).await;
    shutdown_with_deadline(b).await;
}

#[tokio::test]
async fn paged_order_and_run_id_tie_break() {
    let (_tmp, root) = test_profile_dir("page");
    let svc = start_service(&root).await.expect("start");
    register_default_grants(&svc);
    let client = ApiClient::connect(&root).await.expect("connect");

    let mut run_ids = Vec::new();
    for i in 0..3 {
        let adm = client
            .submit_task(&format!("d10a.page.{i:03}"), &sample_submit())
            .await
            .expect("submit")
            .data;
        run_ids.push(adm.run_id);
    }
    // Force identical updated_at so run_id DESC is the only discriminator.
    let tied = "2026-12-17T12:00:00Z";
    for id in &run_ids {
        set_updated_at(&root, *id, tied);
    }

    let page1 = client
        .list_run_summaries("limit=2")
        .await
        .expect("page1")
        .data;
    assert_eq!(page1.items.len(), 2);
    assert!(page1.has_more);
    assert!(page1.next_cursor.is_some());
    let mut expected = run_ids.clone();
    expected.sort();
    expected.reverse(); // run_id DESC
    assert_eq!(page1.items[0].run_id, expected[0]);
    assert_eq!(page1.items[1].run_id, expected[1]);

    let cursor = page1.next_cursor.as_deref().unwrap();
    let page2 = client
        .list_run_summaries(&format!("limit=2&cursor={cursor}"))
        .await
        .expect("page2")
        .data;
    assert_eq!(page2.items.len(), 1);
    assert!(!page2.has_more);
    assert_eq!(page2.items[0].run_id, expected[2]);

    let bad = client
        .list_run_summaries("cursor=not-a-cursor")
        .await
        .expect_err("bad cursor");
    assert_eq!(bad.code(), "invalid_cursor", "{bad:?}");

    shutdown_with_deadline(svc).await;
}

#[tokio::test]
async fn filters_state_task_pending_terminal() {
    let (_tmp, root) = test_profile_dir("filters");
    let svc = start_service(&root).await.expect("start");
    register_default_grants(&svc);
    let client = ApiClient::connect(&root).await.expect("connect");
    let c = caller(&svc);

    let queued = client
        .submit_task("d10a.filt.q", &sample_submit())
        .await
        .expect("q")
        .data;
    let waiting = client
        .submit_task("d10a.filt.w", &sample_submit())
        .await
        .expect("w")
        .data;
    svc.store
        .transition_run(
            waiting.run_id,
            RunState::Running,
            EventKind::StateChanged,
            None,
            None,
        )
        .unwrap();
    let decision = DecisionPrompt {
        decision_id: Uuid::new_v4(),
        run_id: waiting.run_id,
        kind: "select_source".into(),
        option_ids: vec!["policy-new".into()],
        expires_at: "2099-01-01T00:00:00Z".into(),
    };
    svc.store
        .transition_run(
            waiting.run_id,
            RunState::WaitingForInput,
            EventKind::DecisionRequested,
            Some(decision.clone()),
            None,
        )
        .unwrap();

    let terminal = client
        .submit_task("d10a.filt.t", &sample_submit())
        .await
        .expect("t")
        .data;
    svc.store
        .transition_run(
            terminal.run_id,
            RunState::Running,
            EventKind::StateChanged,
            None,
            None,
        )
        .unwrap();
    svc.store
        .transition_run(
            terminal.run_id,
            RunState::Verifying,
            EventKind::StateChanged,
            None,
            None,
        )
        .unwrap();
    svc.store
        .transition_run(
            terminal.run_id,
            RunState::Succeeded,
            EventKind::Settled,
            None,
            Some(sample_succeeded_outcome()),
        )
        .unwrap();

    let by_state = client
        .list_run_summaries("state=queued")
        .await
        .expect("state")
        .data;
    assert!(by_state.items.iter().all(|i| i.state == RunState::Queued));
    assert!(by_state.items.iter().any(|i| i.run_id == queued.run_id));

    let expected_state_ids = [queued.run_id, terminal.run_id];
    let by_multi = client
        .list_run_summaries("state=queued,succeeded")
        .await
        .expect("multi state")
        .data;
    assert_eq!(by_multi.items.len(), expected_state_ids.len());
    for id in expected_state_ids {
        assert!(by_multi.items.iter().any(|i| i.run_id == id));
    }

    let by_repeated = client
        .list_run_summaries("state=queued&state=succeeded")
        .await
        .expect("repeated state params")
        .data;
    assert_eq!(by_repeated.items.len(), expected_state_ids.len());
    for id in expected_state_ids {
        assert!(by_repeated.items.iter().any(|i| i.run_id == id));
    }
    assert_eq!(
        by_multi.items.iter().map(|i| i.run_id).collect::<Vec<_>>(),
        by_repeated
            .items
            .iter()
            .map(|i| i.run_id)
            .collect::<Vec<_>>()
    );

    let by_task = client
        .list_run_summaries(&format!("task_id={}", queued.task_id))
        .await
        .expect("task")
        .data;
    assert!(by_task.items.iter().all(|i| i.task_id == queued.task_id));

    let pending = client
        .list_run_summaries("pending_decisions=true")
        .await
        .expect("pending")
        .data;
    assert_eq!(pending.items.len(), 1);
    assert_eq!(pending.items[0].run_id, waiting.run_id);
    assert!(pending.items[0].pending_decision.is_some());
    assert_eq!(
        pending.items[0]
            .pending_decision
            .as_ref()
            .unwrap()
            .decision_id,
        decision.decision_id
    );

    let terms = client
        .list_run_summaries("terminal_only=true")
        .await
        .expect("terminal")
        .data;
    assert!(terms.items.iter().all(|i| i.state.is_terminal()));
    assert!(terms.items.iter().any(|i| i.run_id == terminal.run_id));

    // Resolve waiting decision via store transition and confirm summary drops pending.
    svc.store
        .transition_run(
            waiting.run_id,
            RunState::Running,
            EventKind::DecisionResolved,
            None,
            None,
        )
        .unwrap();
    let after = svc
        .store
        .get_run_summary(c, waiting.run_id)
        .expect("summary after resolve");
    assert_eq!(after.state, RunState::Running);
    assert!(after.pending_decision.is_none());

    let exe = build_apollo_cli();
    let cli_multi = apollo(
        &exe,
        &root,
        &["run", "list", "--state", "queued", "--state", "succeeded"],
    )
    .await;
    assert!(
        cli_multi.status.success(),
        "cli multi state: {}",
        String::from_utf8_lossy(&cli_multi.stderr)
    );

    let _ = DEFAULT_RUN_SUMMARY_LIMIT;
    shutdown_with_deadline(svc).await;
}

#[tokio::test]
async fn revocation_redacts_list_and_exact_including_decision_selected_source() {
    let (_tmp, root) = test_profile_dir("revoke");
    let svc = start_service(&root).await.expect("start");
    register_default_grants(&svc);
    let client = ApiClient::connect(&root).await.expect("connect");
    let c = caller(&svc);

    // Two-source run: revoke a submitted source.
    let two = client
        .submit_task("d10a.rev.two", &sample_submit())
        .await
        .expect("two")
        .data;
    svc.store
        .transition_run(
            two.run_id,
            RunState::Running,
            EventKind::StateChanged,
            None,
            None,
        )
        .unwrap();
    svc.store
        .transition_run(
            two.run_id,
            RunState::Verifying,
            EventKind::StateChanged,
            None,
            None,
        )
        .unwrap();
    let outcome = sample_succeeded_outcome();
    let report_ref = outcome.report.clone().unwrap();
    svc.store
        .transition_run(
            two.run_id,
            RunState::Succeeded,
            EventKind::Settled,
            None,
            Some(outcome),
        )
        .unwrap();

    let before = client
        .get_run_summary(two.run_id)
        .await
        .expect("before")
        .data;
    assert_eq!(before.goal.as_deref(), Some("Compare policy revisions."));
    assert_eq!(before.project_id.as_deref(), Some("policies"));
    assert!(before.submitted_source_ids.is_some());
    assert_eq!(before.report.as_ref().unwrap().ref_id, report_ref.ref_id);

    svc.store
        .revoke_fixture_source("policies", "policy-old")
        .unwrap();
    let after = client
        .get_run_summary(two.run_id)
        .await
        .expect("after")
        .data;
    assert!(after.goal.is_none());
    assert!(after.project_id.is_none());
    assert!(after.submitted_source_ids.is_none());
    assert!(after.pending_decision.is_none());
    assert_eq!(after.run_id, two.run_id);
    assert_eq!(after.state, RunState::Succeeded);
    assert!(!after.checks.is_empty());
    assert_eq!(after.report.as_ref().unwrap().ref_id, report_ref.ref_id);
    assert_eq!(after.report.as_ref().unwrap().sha256, report_ref.sha256);

    let listed = client.list_run_summaries("").await.expect("list").data;
    let item = listed
        .items
        .iter()
        .find(|i| i.run_id == two.run_id)
        .expect("listed");
    assert!(item.goal.is_none());
    assert!(item.project_id.is_none());

    // Restore submitted-source grant, then exercise decision-selected source revocation.
    svc.store
        .register_fixture_source("policies", "policy-old", None)
        .unwrap();
    let one = client
        .submit_task("d10a.rev.one", &one_source_submit())
        .await
        .expect("one")
        .data;
    svc.store
        .transition_run(
            one.run_id,
            RunState::Running,
            EventKind::StateChanged,
            None,
            None,
        )
        .unwrap();
    let prompt = svc
        .store
        .open_source_decision(
            one.run_id,
            vec!["policy-new".into()],
            ChronoDuration::hours(1),
        )
        .expect("open decision");
    assert_eq!(prompt.kind, "select_source");
    svc.store
        .respond_to_decision(
            c,
            one.run_id,
            prompt.decision_id,
            &ValidatedDecisionResponse::Select("policy-new".into()),
        )
        .expect("select source");
    svc.store
        .transition_run(
            one.run_id,
            RunState::Verifying,
            EventKind::StateChanged,
            None,
            None,
        )
        .unwrap();
    svc.store
        .transition_run(
            one.run_id,
            RunState::Succeeded,
            EventKind::Settled,
            None,
            Some(sample_succeeded_outcome()),
        )
        .unwrap();

    let authorized = svc.store.get_run_summary(c, one.run_id).unwrap();
    assert!(authorized.goal.is_some());

    svc.store
        .revoke_fixture_source("policies", "policy-new")
        .unwrap();
    let redacted = svc.store.get_run_summary(c, one.run_id).unwrap();
    assert!(redacted.goal.is_none());
    assert!(redacted.project_id.is_none());
    assert!(redacted.submitted_source_ids.is_none());
    assert_eq!(redacted.run_id, one.run_id);

    shutdown_with_deadline(svc).await;
}

#[tokio::test]
async fn retry_lineage_and_report_ref_survive_restart() {
    let (_tmp, root) = test_profile_dir("lineage");
    let svc = start_service(&root).await.expect("start");
    register_default_grants(&svc);
    let client = ApiClient::connect(&root).await.expect("connect");

    let first = client
        .submit_task("d10a.line.001", &sample_submit())
        .await
        .expect("first")
        .data;
    svc.store
        .transition_run(
            first.run_id,
            RunState::Running,
            EventKind::StateChanged,
            None,
            None,
        )
        .unwrap();
    svc.store
        .transition_run(
            first.run_id,
            RunState::Verifying,
            EventKind::StateChanged,
            None,
            None,
        )
        .unwrap();
    let outcome = sample_succeeded_outcome();
    let report_ref = outcome.report.clone().unwrap();
    // Fail first attempt so retry is allowed.
    let failed = Outcome {
        state: TerminalOutcomeState::Failed,
        reason: Some("needs_retry".into()),
        checks: outcome.checks.clone(),
        report: None,
        evidence: outcome.evidence.clone(),
        reconciliation_required: false,
        extra: Default::default(),
    };
    svc.store
        .transition_run(
            first.run_id,
            RunState::Failed,
            EventKind::Settled,
            None,
            Some(failed),
        )
        .unwrap();

    let retry = client
        .retry_run(first.run_id, "d10a.line.retry.001")
        .await
        .expect("retry")
        .data;
    assert_ne!(retry.run_id, first.run_id);

    let summary = client
        .get_run_summary(retry.run_id)
        .await
        .expect("child summary")
        .data;
    assert_eq!(summary.parent_run_id, Some(first.run_id));
    assert_eq!(summary.attempt_number, 2);
    assert_eq!(summary.task_id, first.task_id);

    // Settle child with exact report and restart.
    svc.store
        .transition_run(
            retry.run_id,
            RunState::Running,
            EventKind::StateChanged,
            None,
            None,
        )
        .unwrap();
    svc.store
        .transition_run(
            retry.run_id,
            RunState::Verifying,
            EventKind::StateChanged,
            None,
            None,
        )
        .unwrap();
    let child_outcome = Outcome {
        state: TerminalOutcomeState::Succeeded,
        reason: None,
        checks: outcome.checks,
        report: Some(report_ref.clone()),
        evidence: outcome.evidence,
        reconciliation_required: false,
        extra: Default::default(),
    };
    svc.store
        .transition_run(
            retry.run_id,
            RunState::Succeeded,
            EventKind::Settled,
            None,
            Some(child_outcome),
        )
        .unwrap();

    shutdown_with_deadline(svc).await;

    let svc2 = start_service(&root).await.expect("restart");
    let client2 = ApiClient::connect(&root).await.expect("reconnect");
    let after = client2
        .get_run_summary(retry.run_id)
        .await
        .expect("after restart")
        .data;
    assert_eq!(after.parent_run_id, Some(first.run_id));
    assert_eq!(after.report.as_ref().unwrap().ref_id, report_ref.ref_id);
    assert_eq!(after.report.as_ref().unwrap().sha256, report_ref.sha256);
    assert!(after.settled_at.is_some());

    let exe = build_apollo_cli();
    let cli = apollo(&exe, &root, &["run", "summary", &retry.run_id.to_string()]).await;
    assert!(
        cli.status.success(),
        "{}",
        String::from_utf8_lossy(&cli.stderr)
    );
    let cli_env: apollo_core::wire::RunSummaryEnvelope =
        serde_json::from_slice(&cli.stdout).expect("cli summary");
    assert_eq!(cli_env.data.run_id, retry.run_id);
    assert_eq!(
        cli_env.data.report.as_ref().unwrap().ref_id,
        report_ref.ref_id
    );

    shutdown_with_deadline(svc2).await;
}

#[tokio::test]
async fn pending_decisions_skips_revoked_waiting_before_visible_page() {
    let (_tmp, root) = test_profile_dir("pending-revoked");
    let svc = start_service(&root).await.expect("start");
    register_default_grants(&svc);
    let client = ApiClient::connect(&root).await.expect("connect");
    let c = caller(&svc);

    let hidden = client
        .submit_task("d10a.pending.hidden", &policy_new_only_submit())
        .await
        .expect("hidden")
        .data;
    let visible = client
        .submit_task("d10a.pending.visible", &one_source_submit())
        .await
        .expect("visible")
        .data;

    for (run_id, option) in [
        (hidden.run_id, "policy-new"),
        (visible.run_id, "policy-new"),
    ] {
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
            option_ids: vec![option.into()],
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
    }

    // Hidden run sorts first; revoking its submitted source drops pending_decision in projection.
    set_updated_at(&root, hidden.run_id, "2099-06-02T12:00:00Z");
    set_updated_at(&root, visible.run_id, "2099-06-01T12:00:00Z");
    svc.store
        .revoke_fixture_source("policies", "policy-new")
        .unwrap();

    let page = client
        .list_run_summaries("pending_decisions=true&limit=1")
        .await
        .expect("pending page")
        .data;
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].run_id, visible.run_id);
    assert!(page.items[0].pending_decision.is_some());
    assert!(!page.has_more);

    let hidden_summary = svc.store.get_run_summary(c, hidden.run_id).unwrap();
    assert_eq!(hidden_summary.state, RunState::WaitingForInput);
    assert!(hidden_summary.pending_decision.is_none());

    let history = client.list_run_summaries("").await.expect("history").data;
    assert!(history.items.iter().any(|i| i.run_id == hidden.run_id));

    shutdown_with_deadline(svc).await;
}

#[tokio::test]
async fn list_run_summaries_malformed_query_returns_invalid_request_json() {
    use apollo_core::protocol::Version;
    use reqwest::Method;
    const V10: Version = Version { major: 1, minor: 0 };

    let (_tmp, root) = test_profile_dir("bad-query");
    let svc = start_service(&root).await.expect("start");
    let client = ApiClient::connect(&root).await.expect("connect");

    for query in [
        "limit=abc",
        "pending_decisions=maybe",
        "terminal_only=1",
        "task_id=not-a-valid-uuid",
        "state=",
    ] {
        let (status, body) = client
            .raw_at_version(
                Method::GET,
                &format!("/v1/run-summaries?{query}"),
                V10,
                None,
                None,
            )
            .await
            .expect("raw");
        assert_eq!(status, 400, "query {query}");
        assert_eq!(body["error"]["code"], "invalid_request");
    }

    shutdown_with_deadline(svc).await;
}

#[tokio::test]
async fn store_filter_default_limit_constant() {
    assert_eq!(DEFAULT_RUN_SUMMARY_LIMIT, 20);
    let filter = RunSummaryListFilter {
        limit: DEFAULT_RUN_SUMMARY_LIMIT,
        ..Default::default()
    };
    assert_eq!(filter.limit, 20);
}
