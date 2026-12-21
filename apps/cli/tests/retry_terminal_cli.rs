#![cfg(windows)]

//! `apollo retry` on a succeeded run prints the same snapshot projection as `apollo show` under
//! both negotiated protocol versions. The 1.0 service only advertises a 1.0 range, so the real
//! binary negotiates it. The provider is the offline fake adapter.

use std::path::Path;
use std::time::Duration;

use apollo_client::ApiClient;
use apollo_core::execution::{AdapterKind, ExecutionSelection};
use apollo_core::protocol::Range;
use apollo_core::wire::{RunState, Submit};
use apollo_service::api::FixtureHooks;
use apollo_service::bootstrap::{start_service_with_metrics, ListenerMetrics, RunningService};
use apollo_service::execution::{AdapterRegistry, ExecutionRuntime, FakeAdapter};
use apollo_service::executor::ExecutorConfig;
use apollo_service::store::exec::ProfileInput;
use serde_json::Value;
use tempfile::tempdir;
use tokio::process::Command;
use uuid::Uuid;

const KIND: AdapterKind = AdapterKind::CliCodex;

async fn start(root: &Path, advertised: Option<Range>) -> RunningService {
    let mut adapters = AdapterRegistry::default();
    adapters.register(FakeAdapter::new(KIND));
    start_service_with_metrics(
        root,
        ListenerMetrics {
            fixture_hooks: FixtureHooks {
                advertised_protocol_range: advertised,
                ..Default::default()
            },
            executor_config: ExecutorConfig {
                execution: ExecutionRuntime {
                    adapters,
                    barriers: None,
                },
                ..ExecutorConfig::default()
            },
            ..Default::default()
        },
    )
    .await
    .expect("start service")
}

async fn apollo(root: &Path, args: &[&str]) -> (Option<i32>, Value, String) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_apollo-runner"));
    cmd.arg("--data-dir")
        .arg(root)
        .args(args)
        .kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_secs(60), cmd.output())
        .await
        .expect("CLI timed out")
        .expect("CLI");
    (
        out.status.code(),
        serde_json::from_slice(&out.stdout).unwrap_or(Value::Null),
        String::from_utf8_lossy(&out.stderr).to_string(),
    )
}

/// Returns the `data` both commands printed.
async fn assert_terminal_retry(root: &Path, service: &RunningService, run: Uuid) -> Value {
    let rows = || -> (i64, i64, i64) {
        service
            .store
            .with_connection(|c| {
                Ok((
                    c.query_row("SELECT COUNT(*) FROM runs", [], |r| r.get(0))?,
                    c.query_row("SELECT COUNT(*) FROM run_events", [], |r| r.get(0))?,
                    c.query_row("SELECT COUNT(*) FROM idempotency_receipts", [], |r| {
                        r.get(0)
                    })?,
                ))
            })
            .unwrap()
    };
    let run = run.to_string();
    let (code, shown, stderr) = apollo(root, &["show", &run]).await;
    assert_eq!(code, Some(0), "{stderr}");
    let before = rows();
    let key = format!("cli.terminal.{}", Uuid::new_v4());
    let (code, retried, stderr) = apollo(root, &["retry", &run, "--key", &key]).await;
    assert_ne!(code, Some(0));
    assert!(stderr.contains("already_terminal"), "{stderr}");
    assert_eq!(retried["data"], shown["data"]);
    assert_eq!(rows(), before, "terminal retry created work");
    retried["data"].clone()
}

#[tokio::test]
async fn retry_of_succeeded_run_prints_the_negotiated_snapshot() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("data");
    let scope = dir.path().join("scope");
    std::fs::create_dir_all(&scope).unwrap();
    std::fs::write(scope.join("old.md"), b"# Policy v1\n\nRetention: 30 days\n").unwrap();
    std::fs::write(scope.join("new.md"), b"# Policy v2\n\nRetention: 90 days\n").unwrap();

    let service = start(&root, None).await;
    service
        .store
        .register_fixture_project_with_scope("policies", &scope)
        .unwrap();
    for (id, file) in [("policy-old", "old.md"), ("policy-new", "new.md")] {
        service
            .store
            .register_fixture_source("policies", id, Some(file))
            .unwrap();
    }
    service
        .store
        .exec_put_profile(&ProfileInput::new("codex", KIND))
        .unwrap();
    service
        .store
        .exec_set_destination_approval("policies", KIND.canonical_destination(), true, None)
        .unwrap();
    let client = ApiClient::connect(&root).await.expect("connect");
    client.probe_profile("codex").await.expect("probe");
    let submit = Submit {
        project_id: "policies".into(),
        goal: "Compare policy revisions".into(),
        source_ids: vec!["policy-old".into(), "policy-new".into()],
    };
    let plain = client
        .submit_task("cli.terminal.plain", &submit)
        .await
        .expect("deterministic admit")
        .data
        .run_id;
    let selected = client
        .submit_task_selected(
            "cli.terminal.selected",
            &submit,
            &ExecutionSelection {
                profile_id: "codex".into(),
                profile_revision: None,
            },
        )
        .await
        .expect("selected admit")
        .data
        .run_id;
    for run in [plain, selected] {
        let snap = client.wait_for_run(run).await.expect("terminal");
        assert_eq!(snap.state, RunState::Succeeded);
    }

    let data = assert_terminal_retry(&root, &service, plain).await;
    assert_eq!(data.get("execution"), Some(&Value::Null));
    let data = assert_terminal_retry(&root, &service, selected).await;
    assert_eq!(data["execution"]["profile_id"], "codex");
    service.shutdown().await.expect("shutdown");

    let only_v10 = Range {
        major: 1,
        min_minor: 0,
        max_minor: 0,
    };
    let service = start(&root, Some(only_v10)).await;
    for run in [plain, selected] {
        let data = assert_terminal_retry(&root, &service, run).await;
        assert_eq!(data["run_id"], run.to_string());
        assert!(data.get("execution").is_none(), "{data}");
    }
    service.shutdown().await.expect("shutdown");
}
