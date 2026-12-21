#![cfg(windows)]

use std::path::{Path, PathBuf};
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

async fn apollo(exe: &Path, root: &Path, args: &[&str]) -> std::process::Output {
    let mut command = Command::new(exe);
    command
        .arg("--data-dir")
        .arg(root)
        .args(args)
        .kill_on_drop(true);
    tokio::time::timeout(Duration::from_secs(15), command.output())
        .await
        .expect("apollo command timed out")
        .expect("apollo")
}

#[tokio::test]
async fn c24_cli_run_lifecycle_gate() {
    let exe = build_apollo_cli();
    let dir = tempdir().unwrap();
    let root = dir.path().join("c24-gate");
    let service = start_service(&root).await.unwrap();
    register_default_grants(&service);

    let submit = apollo(
        &exe,
        &root,
        &[
            "submit",
            "--project",
            "policies",
            "--goal",
            "C2.4 gate",
            "--source",
            "policy-old",
            "--source",
            "policy-new",
            "--key",
            "c24.gate.sub:001",
        ],
    )
    .await;
    assert!(
        submit.status.success(),
        "submit stderr={}",
        String::from_utf8_lossy(&submit.stderr)
    );
    let run1: Uuid = serde_json::from_slice::<serde_json::Value>(&submit.stdout).unwrap()["data"]
        ["run_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();

    let show = apollo(&exe, &root, &["show", &run1.to_string()]).await;
    assert!(show.status.success());
    let snap1: serde_json::Value = serde_json::from_slice(&show.stdout).unwrap();
    assert_eq!(snap1["data"]["run_id"], run1.to_string());

    let stop = apollo(&exe, &root, &["stop", &run1.to_string()]).await;
    assert!(stop.status.success());
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&stop.stdout).unwrap()["data"]["state"],
        "cancelled"
    );

    let watch = apollo(&exe, &root, &["watch", &run1.to_string(), "--after", "0"]).await;
    assert!(watch.status.success());
    let mut saw_cancel = false;
    for line in watch
        .stdout
        .split(|b| *b == b'\n')
        .filter(|l| !l.is_empty())
    {
        let ev: serde_json::Value = serde_json::from_slice(line).unwrap();
        if ev["data"]["state"] == "cancelled" {
            saw_cancel = true;
        }
    }
    assert!(saw_cancel);

    let retry = apollo(
        &exe,
        &root,
        &["retry", &run1.to_string(), "--key", "c24.gate.retry:001"],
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

    let replay = apollo(
        &exe,
        &root,
        &["retry", &run1.to_string(), "--key", "c24.gate.retry:001"],
    )
    .await;
    assert!(replay.status.success());
    let replay_body: serde_json::Value = serde_json::from_slice(&replay.stdout).unwrap();
    assert_eq!(replay_body["data"]["replayed"], true);
    assert_eq!(replay_body["data"]["run_id"], run2.to_string());

    let store = service.store.clone();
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

    let wait = apollo(&exe, &root, &["wait", &run2.to_string()]).await;
    assert_eq!(wait.status.code(), Some(0));
    let final_snap: serde_json::Value = serde_json::from_slice(&wait.stdout).unwrap();
    assert_eq!(final_snap["data"]["state"], "succeeded");
    assert_eq!(final_snap["data"]["attempt_number"], 2);

    let old = apollo(&exe, &root, &["show", &run1.to_string()]).await;
    assert!(old.status.success());
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&old.stdout).unwrap()["data"]["attempt_number"],
        1
    );

    tokio::time::timeout(Duration::from_secs(10), service.shutdown())
        .await
        .unwrap()
        .unwrap();
}
