#![cfg(windows)]

use std::time::Duration;

use apollo_core::runs::EventKind;
use apollo_core::wire::{ArtifactRef, Check, EvidenceRef, Outcome, RunState, TerminalOutcomeState};
use apollo_service::bootstrap::{start_service, RunningService};
use tempfile::tempdir;
use tokio::process::Command;
use uuid::Uuid;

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

fn register_default_grants(svc: &RunningService) {
    svc.store.register_fixture_project("policies").unwrap();
    svc.store
        .register_fixture_source("policies", "policy-old", None)
        .unwrap();
    svc.store
        .register_fixture_source("policies", "policy-new", None)
        .unwrap();
}

async fn apollo_cmd(root: &std::path::Path, args: &[&str]) -> std::process::Output {
    let apollo = env!("CARGO_BIN_EXE_apollo-runner");
    let mut cmd = Command::new(apollo);
    cmd.arg("--data-dir").arg(root);
    for arg in args {
        cmd.arg(arg);
    }
    tokio::time::sleep(Duration::from_millis(50)).await;
    cmd.output().await.expect("apollo subprocess")
}

#[tokio::test]
async fn submit_idempotency_replay_via_cli() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("submit-profile");
    let service = start_service(&root).await.unwrap();
    register_default_grants(&service);
    tokio::time::sleep(Duration::from_millis(200)).await;

    let base = [
        "submit",
        "--project",
        "policies",
        "--goal",
        "CLI submit",
        "--source",
        "policy-old",
        "--source",
        "policy-new",
        "--key",
        "c24.cli.submit:001",
    ];
    let first = apollo_cmd(&root, &base).await;
    assert!(
        first.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&first.stderr)
    );
    let adm1: serde_json::Value = serde_json::from_slice(&first.stdout).unwrap();
    assert_eq!(adm1["data"]["replayed"], false);

    let second = apollo_cmd(&root, &base).await;
    assert!(second.status.success());
    let adm2: serde_json::Value = serde_json::from_slice(&second.stdout).unwrap();
    assert_eq!(adm2["data"]["replayed"], true);
    assert_eq!(adm1["data"]["run_id"], adm2["data"]["run_id"]);

    service.shutdown().await.unwrap();
}

#[tokio::test]
async fn show_reports_exact_old_attempt_after_retry() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("show-profile");
    let service = start_service(&root).await.unwrap();
    register_default_grants(&service);
    tokio::time::sleep(Duration::from_millis(200)).await;

    let submit = apollo_cmd(
        &root,
        &[
            "submit",
            "--project",
            "policies",
            "--goal",
            "Show old attempt",
            "--source",
            "policy-old",
            "--source",
            "policy-new",
            "--key",
            "c24.cli.show.sub:001",
        ],
    )
    .await;
    assert!(submit.status.success());
    let run1: Uuid = serde_json::from_slice::<serde_json::Value>(&submit.stdout).unwrap()["data"]
        ["run_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();

    let stop = apollo_cmd(&root, &["stop", &run1.to_string()]).await;
    assert!(stop.status.success());

    let retry = apollo_cmd(
        &root,
        &[
            "retry",
            &run1.to_string(),
            "--key",
            "c24.cli.show.retry:001",
        ],
    )
    .await;
    assert!(retry.status.success());
    let run2: Uuid = serde_json::from_slice::<serde_json::Value>(&retry.stdout).unwrap()["data"]
        ["run_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    assert_ne!(run1, run2);

    let show_old = apollo_cmd(&root, &["show", &run1.to_string()]).await;
    assert!(show_old.status.success());
    let snap: serde_json::Value = serde_json::from_slice(&show_old.stdout).unwrap();
    assert_eq!(snap["data"]["run_id"], run1.to_string());
    assert_eq!(snap["data"]["attempt_number"], 1);
    assert_eq!(snap["data"]["state"], "cancelled");

    service.shutdown().await.unwrap();
}

#[tokio::test]
async fn watch_emits_ordered_events_after_stop() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("watch-profile");
    let service = start_service(&root).await.unwrap();
    register_default_grants(&service);
    tokio::time::sleep(Duration::from_millis(200)).await;

    let submit = apollo_cmd(
        &root,
        &[
            "submit",
            "--project",
            "policies",
            "--goal",
            "Watch ordering",
            "--source",
            "policy-old",
            "--source",
            "policy-new",
            "--key",
            "c24.cli.watch:001",
        ],
    )
    .await;
    let run_id: Uuid = serde_json::from_slice::<serde_json::Value>(&submit.stdout).unwrap()["data"]
        ["run_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();

    let stop = apollo_cmd(&root, &["stop", &run_id.to_string()]).await;
    assert!(stop.status.success());

    let watch = apollo_cmd(&root, &["watch", &run_id.to_string(), "--after", "0"]).await;
    assert!(
        watch.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&watch.stderr)
    );
    let mut prev_seq = 0i64;
    for line in watch
        .stdout
        .split(|b| *b == b'\n')
        .filter(|l| !l.is_empty())
    {
        let value: serde_json::Value = serde_json::from_slice(line).unwrap();
        let seq = value["data"]["seq"].as_i64().unwrap();
        assert!(seq > prev_seq, "seq must strictly increase");
        prev_seq = seq;
    }
    assert!(prev_seq >= 2, "expected stop transition events");

    service.shutdown().await.unwrap();
}

#[tokio::test]
async fn wait_returns_typed_exits_for_cancelled_and_succeeded() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("wait-profile");
    let service = start_service(&root).await.unwrap();
    register_default_grants(&service);
    tokio::time::sleep(Duration::from_millis(200)).await;

    let submit = apollo_cmd(
        &root,
        &[
            "submit",
            "--project",
            "policies",
            "--goal",
            "Wait cancelled",
            "--source",
            "policy-old",
            "--source",
            "policy-new",
            "--key",
            "c24.cli.wait.cancel:001",
        ],
    )
    .await;
    let run_cancel: Uuid = serde_json::from_slice::<serde_json::Value>(&submit.stdout).unwrap()
        ["data"]["run_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    assert!(apollo_cmd(&root, &["stop", &run_cancel.to_string()])
        .await
        .status
        .success());
    let wait_cancel = apollo_cmd(&root, &["wait", &run_cancel.to_string()]).await;
    assert_eq!(wait_cancel.status.code(), Some(8));

    let submit2 = apollo_cmd(
        &root,
        &[
            "submit",
            "--project",
            "policies",
            "--goal",
            "Wait succeeded",
            "--source",
            "policy-old",
            "--source",
            "policy-new",
            "--key",
            "c24.cli.wait.succ:001",
        ],
    )
    .await;
    let run_succ: Uuid = serde_json::from_slice::<serde_json::Value>(&submit2.stdout).unwrap()
        ["data"]["run_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let store = service.store.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(30)).await;
        store
            .transition_run(
                run_succ,
                RunState::Running,
                EventKind::StateChanged,
                None,
                None,
            )
            .unwrap();
        store
            .transition_run(
                run_succ,
                RunState::Verifying,
                EventKind::StateChanged,
                None,
                None,
            )
            .unwrap();
        store
            .transition_run(
                run_succ,
                RunState::Succeeded,
                EventKind::Settled,
                None,
                Some(sample_succeeded_outcome()),
            )
            .unwrap();
    });
    let wait_succ = apollo_cmd(&root, &["wait", &run_succ.to_string()]).await;
    assert_eq!(wait_succ.status.code(), Some(0));
    let snap: serde_json::Value = serde_json::from_slice(&wait_succ.stdout).unwrap();
    assert_eq!(snap["data"]["state"], "succeeded");

    service.shutdown().await.unwrap();
}

#[tokio::test]
async fn watch_missing_run_and_invalid_cursor_typed_failures() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("watch-err-profile");
    let service = start_service(&root).await.unwrap();
    register_default_grants(&service);
    tokio::time::sleep(Duration::from_millis(200)).await;

    let missing = Uuid::new_v4();
    let not_found = apollo_cmd(&root, &["watch", &missing.to_string()]).await;
    assert_eq!(not_found.status.code(), Some(5));

    let submit = apollo_cmd(
        &root,
        &[
            "submit",
            "--project",
            "policies",
            "--goal",
            "Invalid cursor",
            "--source",
            "policy-old",
            "--source",
            "policy-new",
            "--key",
            "c24.cli.watch.cursor:001",
        ],
    )
    .await;
    assert!(submit.status.success());
    let run_id: Uuid = serde_json::from_slice::<serde_json::Value>(&submit.stdout).unwrap()["data"]
        ["run_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();

    let bad_cursor = apollo_cmd(&root, &["watch", &run_id.to_string(), "--after", "99999"]).await;
    assert_eq!(bad_cursor.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&bad_cursor.stderr).contains("invalid_cursor"));

    service.shutdown().await.unwrap();
}

#[tokio::test]
async fn show_missing_run_typed_failure() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("missing-profile");
    let service = start_service(&root).await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;

    let missing = Uuid::new_v4();
    let out = apollo_cmd(&root, &["show", &missing.to_string()]).await;
    assert_eq!(out.status.code(), Some(5));
    assert!(String::from_utf8_lossy(&out.stderr).contains("not_found"));

    service.shutdown().await.unwrap();
}
