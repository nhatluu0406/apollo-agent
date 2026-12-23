#![cfg(windows)]

//! C6.2 — the real `apollo` binary against a normal service whose execution runtime holds
//! offline fake adapters. No process, network or provider outside this test is started.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use apollo_core::execution::AdapterKind;
use apollo_service::bootstrap::{start_service_with_metrics, ListenerMetrics, RunningService};
use apollo_service::execution::{AdapterRegistry, ExecutionRuntime, FakeAdapter};
use apollo_service::executor::ExecutorConfig;
use apollo_service::store::exec::ProfileInput;
use tempfile::tempdir;
use tokio::process::Command;

const CODEX: AdapterKind = AdapterKind::CliCodex;

async fn start(root: &Path, scope: &Path) -> (RunningService, Arc<FakeAdapter>) {
    let adapter = FakeAdapter::new(CODEX);
    let mut registry = AdapterRegistry::default();
    registry.register(adapter.clone());
    let svc = start_service_with_metrics(
        root,
        ListenerMetrics {
            executor_config: ExecutorConfig {
                execution: ExecutionRuntime {
                    adapters: registry,
                    barriers: None,
                },
                ..ExecutorConfig::default()
            },
            ..ListenerMetrics::default()
        },
    )
    .await
    .unwrap();
    svc.store
        .register_fixture_project_with_scope("policies", scope)
        .unwrap();
    for (id, file) in [("policy-old", "old.md"), ("policy-new", "new.md")] {
        svc.store
            .register_fixture_source("policies", id, Some(file))
            .unwrap();
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    (svc, adapter)
}

async fn apollo(root: &Path, args: &[&str]) -> (Option<i32>, serde_json::Value, String) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_apollo-runner"));
    cmd.arg("--data-dir")
        .arg(root)
        .args(args)
        .kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_secs(60), cmd.output())
        .await
        .expect("CLI timed out")
        .expect("CLI");
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let json = serde_json::from_str(stdout.lines().next().unwrap_or("null"))
        .unwrap_or(serde_json::Value::Null);
    (
        out.status.code(),
        json,
        String::from_utf8_lossy(&out.stderr).to_string(),
    )
}

fn submit_args<'a>(key: &'a str, extra: &[&'a str]) -> Vec<&'a str> {
    let mut args = vec![
        "submit",
        "--project",
        "policies",
        "--goal",
        "Compare",
        "--source",
        "policy-old",
        "--source",
        "policy-new",
        "--key",
        key,
    ];
    args.extend_from_slice(extra);
    args
}

#[tokio::test]
async fn cli_selected_execution_probe_submit_show_and_exit_codes() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("data");
    let scope = dir.path().join("scope");
    std::fs::create_dir_all(&scope).unwrap();
    std::fs::write(scope.join("old.md"), b"# Policy v1\n\nRetention: 30 days\n").unwrap();
    std::fs::write(scope.join("new.md"), b"# Policy v2\n\nRetention: 90 days\n").unwrap();
    let (svc, adapter) = start(&root, &scope).await;

    // Capabilities negotiate 1.1 and advertise execution selection.
    let (code, caps, _) = apollo(&root, &["capabilities"]).await;
    assert_eq!(code, Some(0));
    assert_eq!(caps["data"]["protocol_version"]["minor"], 1);
    assert_eq!(caps["data"]["features"]["execution_selection"], true);

    // Omitted selection keeps the deterministic path and never touches the adapter.
    let (code, plain, _) = apollo(&root, &submit_args("c62.plain", &[])).await;
    assert_eq!(code, Some(0));
    let plain_run = plain["data"]["run_id"].as_str().unwrap().to_string();
    let (code, _, _) = apollo(&root, &["wait", &plain_run]).await;
    assert_eq!(code, Some(0));
    assert_eq!(adapter.executions(), 0);

    // Unknown profile, then a defined but cold profile (no readiness) both exit 5.
    let (code, err, _) = apollo(&root, &submit_args("c62.none", &["--profile", "p1"])).await;
    assert_eq!(code, Some(5), "unknown profile: {err}");
    svc.store
        .exec_put_profile(&ProfileInput::new("p1", CODEX))
        .unwrap();
    svc.store
        .exec_set_destination_approval("policies", CODEX.canonical_destination(), true, None)
        .unwrap();
    let (code, _, _) = apollo(&root, &submit_args("c62.cold", &["--profile", "p1"])).await;
    assert_eq!(code, Some(5), "cold readiness is rejected");

    // Probe records readiness; revoking the destination (exit 4).
    let (code, probe, _) = apollo(&root, &["execution", "probe", "p1"]).await;
    assert_eq!(code, Some(0));
    assert_eq!(probe["data"]["profile_id"], "p1");

    // The quota read is advisory: this adapter has none, and readiness is unchanged (X1.5a).
    let (code, quota, _) = apollo(&root, &["execution", "quota", "p1"]).await;
    assert_eq!(code, Some(0), "{quota}");
    assert_eq!(quota["data"]["status"], "unknown");
    assert_eq!(
        quota["data"]["reasons"],
        serde_json::json!(["no_quota_read"])
    );
    assert_eq!(quota["data"]["adapter_kind"], "cli:codex");
    let (code, _, _) = apollo(&root, &["execution", "quota", "nobody"]).await;
    assert_eq!(code, Some(5), "unknown profile");
    svc.store
        .exec_set_destination_approval("policies", CODEX.canonical_destination(), false, None)
        .unwrap();
    let (code, _, _) = apollo(&root, &submit_args("c62.unapproved", &["--profile", "p1"])).await;
    assert_eq!(code, Some(4));
    assert_eq!(adapter.executions(), 0, "rejections have zero effects");

    // Re-approve; a wrong pinned revision is rejected (exit 5), the right one runs.
    svc.store
        .exec_set_destination_approval("policies", CODEX.canonical_destination(), true, None)
        .unwrap();
    let (code, _, _) = apollo(
        &root,
        &submit_args("c62.rev", &["--profile", "p1", "--profile-revision", "99"]),
    )
    .await;
    assert_eq!(code, Some(5));
    let (code, adm, err) = apollo(
        &root,
        &submit_args("c62.ok", &["--profile", "p1", "--profile-revision", "1"]),
    )
    .await;
    assert_eq!(code, Some(0), "stderr={err}");
    let run = adm["data"]["run_id"].as_str().unwrap().to_string();
    let (code, done, _) = apollo(&root, &["wait", &run]).await;
    assert_eq!(code, Some(0), "wait: {done}");
    assert_eq!(adapter.executions(), 1);

    // Replay returns the same run; show prints the strict receipt without invented fields.
    let (code, replay, _) = apollo(
        &root,
        &submit_args("c62.ok", &["--profile", "p1", "--profile-revision", "1"]),
    )
    .await;
    assert_eq!(code, Some(0));
    assert_eq!(replay["data"]["replayed"], true);
    assert_eq!(adapter.executions(), 1, "replay does not redispatch");
    let (code, shown, _) = apollo(&root, &["show", &run]).await;
    assert_eq!(code, Some(0));
    let execution = &shown["data"]["execution"];
    assert_eq!(execution["profile_id"], "p1");
    assert_eq!(execution["profile_revision"], 1);
    assert!(execution["usage"]["status"].is_string());

    svc.shutdown().await.unwrap();

    // The same receipt reopens through a restarted service.
    let (svc, _adapter) = start(&root, &scope).await;
    let (code, again, _) = apollo(&root, &["show", &run]).await;
    assert_eq!(code, Some(0));
    assert_eq!(again["data"]["execution"], *execution);
    svc.shutdown().await.unwrap();
}
