#![cfg(windows)]

//! WF1.1 — the real `apollo` binary submits a reviewed report against a normal service whose
//! runtime holds offline readiness fakes and fixture step adapters. No process, network or
//! provider outside this test is started.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use apollo_core::documents::{SelectMode, SelectWorkspace, WorkspaceTarget};
use apollo_core::execution::{
    AdapterKind, MeasurementStatus, ResolvedIdentity, UsageAmounts, UsageObservation,
};
use apollo_core::sources::sha256_hex;
use apollo_core::workflows::{
    ClaimJudgement, DraftCitation, Finding, ReviewVerdict, StepName, Support, Verdict, WriterDraft,
};
use apollo_service::bootstrap::{start_service_with_metrics, ListenerMetrics, RunningService};
use apollo_service::execution::{AdapterRegistry, DispatchError, ExecutionRuntime, FakeAdapter};
use apollo_service::executor::ExecutorConfig;
use apollo_service::reviewed_report::{
    ReportStepAdapter, ReportStepRegistry, StepOutput, StepRequest,
};
use apollo_service::store::exec::ProfileInput;
use tempfile::tempdir;
use tokio::process::Command;

const WRITER: AdapterKind = AdapterKind::CliCodex;
const REVIEWER: AdapterKind = AdapterKind::CliClaude;

/// Writes one cited finding; the Reviewer rejects when the goal asks it to.
struct Step(AdapterKind);

impl ReportStepAdapter for Step {
    fn adapter_kind(&self) -> AdapterKind {
        self.0
    }

    fn run_step(
        &self,
        request: &StepRequest<'_>,
        _cancel: &dyn Fn() -> bool,
    ) -> Result<StepOutput, DispatchError> {
        let body = match request.step {
            StepName::Write => serde_json::to_vec(&WriterDraft {
                title: "Retention".into(),
                findings: vec![Finding {
                    claim_id: "c1".into(),
                    text: "Retention grew to 90 days".into(),
                    citations: vec!["s1".into()],
                }],
                citations: vec![DraftCitation {
                    citation_id: "s1".into(),
                    ref_id: request.sources[1].ref_id,
                    line_start: 3,
                    line_end: 3,
                    excerpt: "Retention: 90 days".into(),
                }],
            }),
            StepName::Review => {
                let reject = request.goal.contains("reject");
                serde_json::to_vec(&ReviewVerdict {
                    draft_sha256: sha256_hex(request.draft.unwrap()),
                    verdict: if reject {
                        Verdict::Reject
                    } else {
                        Verdict::Approve
                    },
                    claims: vec![ClaimJudgement {
                        claim_id: "c1".into(),
                        support: if reject {
                            Support::Unsupported
                        } else {
                            Support::Supported
                        },
                        note: String::new(),
                    }],
                })
            }
        }
        .unwrap();
        Ok(StepOutput {
            body,
            resolved: ResolvedIdentity::from_evidence(
                self.0,
                self.0.canonical_destination(),
                None,
                None,
                None,
                None,
            ),
            usage: UsageObservation {
                measurement: MeasurementStatus::Reported,
                amounts: UsageAmounts {
                    requests: Some(1),
                    ..UsageAmounts::default()
                },
            },
            provider_request_id: None,
        })
    }
}

async fn start(root: &Path, scope: &Path, steps: bool) -> RunningService {
    let mut registry = AdapterRegistry::default();
    registry.register(FakeAdapter::new(WRITER));
    registry.register(FakeAdapter::new(REVIEWER));
    let mut report_steps = ReportStepRegistry::default();
    if steps {
        report_steps.register(Arc::new(Step(WRITER)));
        report_steps.register(Arc::new(Step(REVIEWER)));
    }
    let svc = start_service_with_metrics(
        root,
        ListenerMetrics {
            executor_config: ExecutorConfig {
                execution: ExecutionRuntime {
                    adapters: registry,
                    barriers: None,
                },
                report_steps,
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
    svc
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

fn submit<'a>(key: &'a str, goal: &'a str, path: &'a str) -> Vec<&'a str> {
    vec![
        "submit",
        "--project",
        "policies",
        "--goal",
        goal,
        "--source",
        "policy-old",
        "--source",
        "policy-new",
        "--key",
        key,
        "--workflow",
        "reviewed_report",
        "--writer",
        "writer",
        "--reviewer",
        "reviewer",
        "--report-path",
        path,
    ]
}

fn scope(dir: &Path) -> std::path::PathBuf {
    let scope = dir.join("scope");
    std::fs::create_dir_all(&scope).unwrap();
    std::fs::write(scope.join("old.md"), b"# Policy v1\n\nRetention: 30 days\n").unwrap();
    std::fs::write(scope.join("new.md"), b"# Policy v2\n\nRetention: 90 days\n").unwrap();
    scope
}

#[tokio::test]
async fn cli_submits_waits_and_reads_reviewed_report_steps() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("data");
    let scope = scope(dir.path());
    let svc = start(&root, &scope, true).await;
    for (profile, kind) in [("writer", WRITER), ("reviewer", REVIEWER)] {
        svc.store
            .exec_put_profile(&ProfileInput::new(profile, kind))
            .unwrap();
        svc.store
            .exec_set_destination_approval("policies", kind.canonical_destination(), true, None)
            .unwrap();
        let (code, _, err) = apollo(&root, &["execution", "probe", profile]).await;
        assert_eq!(code, Some(0), "{err}");
    }
    let (code, caps, _) = apollo(&root, &["capabilities"]).await;
    assert_eq!(code, Some(0));
    assert_eq!(caps["data"]["features"]["reviewed_report"], true);

    // Usage errors exit 2 before contacting the runner.
    let (code, _, _) = apollo(
        &root,
        &[
            "submit",
            "--project",
            "policies",
            "--goal",
            "g",
            "--source",
            "policy-old",
            "--key",
            "u1",
            "--writer",
            "writer",
        ],
    )
    .await;
    assert_eq!(code, Some(2), "report options need the workflow");
    let mut partial = submit("u2", "g", "a.md");
    partial.truncate(partial.len() - 2);
    let (code, _, _) = apollo(&root, &partial).await;
    assert_eq!(code, Some(2), "missing --report-path");
    let (code, _, _) = apollo(
        &root,
        &[
            "submit",
            "--project",
            "policies",
            "--goal",
            "g",
            "--source",
            "policy-old",
            "--key",
            "u3",
            "--max-requests",
            "2",
        ],
    )
    .await;
    assert_eq!(
        code,
        Some(2),
        "report options need the workflow, even the default value"
    );
    let mut with_profile = submit("u4", "g", "a.md");
    with_profile.extend_from_slice(&["--profile", "writer"]);
    let (code, _, _) = apollo(&root, &with_profile).await;
    assert_eq!(code, Some(2), "reviewed_report takes no --profile");
    let (code, _, _) = apollo(
        &root,
        &["run", "step", &uuid::Uuid::nil().to_string(), "draft"],
    )
    .await;
    assert_eq!(code, Some(2));

    // No workspace yet: refused with exit 5.
    let (code, err, _) = apollo(&root, &submit("k0", "Summarize", "q4.md")).await;
    assert_eq!(code, Some(5), "{err}");
    svc.workspaces
        .select(
            "ws",
            &SelectWorkspace {
                target: WorkspaceTarget::PortableDefault,
                mode: SelectMode::Create,
                expected_binding_rev: 0,
            },
        )
        .unwrap();

    // Success: wait exits 0 and both step receipts read back.
    let (code, adm, err) = apollo(&root, &submit("k1", "Summarize", "q4.md")).await;
    assert_eq!(code, Some(0), "{err}");
    let run = adm["data"]["run_id"].as_str().unwrap().to_string();
    let (code, done, _) = apollo(&root, &["wait", &run]).await;
    assert_eq!(code, Some(0), "{done}");
    let (code, shown, _) = apollo(&root, &["show", &run]).await;
    assert_eq!(code, Some(0));
    let wf = &shown["data"]["workflow"];
    assert_eq!(wf["published"]["revision"], 1);
    assert!(shown["data"]["execution"].is_null());
    for step in ["write", "review"] {
        let (code, receipt, err) = apollo(&root, &["run", "step", &run, step]).await;
        assert_eq!(code, Some(0), "{step}: {err}");
        assert!(receipt["data"]["profile_id"].is_string());
    }
    // Replay and a reused path.
    let (code, replay, _) = apollo(&root, &submit("k1", "Summarize", "q4.md")).await;
    assert_eq!(code, Some(0));
    assert_eq!(replay["data"]["run_id"].as_str(), Some(run.as_str()));
    let (code, _, _) = apollo(&root, &submit("k2", "Summarize", "q4.md")).await;
    assert_eq!(code, Some(5), "path_occupied");

    // The default workflow named explicitly keeps the comparison `--profile` selection.
    let (code, cmp, err) = apollo(
        &root,
        &[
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
            "c1",
            "--workflow",
            "comparison",
            "--profile",
            "writer",
        ],
    )
    .await;
    assert_eq!(code, Some(0), "{err}");
    let compared = cmp["data"]["run_id"].as_str().unwrap().to_string();
    let (code, done, _) = apollo(&root, &["wait", &compared]).await;
    assert_eq!(code, Some(0), "{done}");
    let (_, shown, _) = apollo(&root, &["show", &compared]).await;
    assert_eq!(
        shown["data"]["execution"]["profile_id"], "writer",
        "{shown}"
    );
    assert!(shown["data"]["workflow"].is_null(), "{shown}");

    // A rejected review fails the run: wait exits 7 and nothing is published.
    let (code, adm, _) = apollo(&root, &submit("k3", "Please reject", "r.md")).await;
    assert_eq!(code, Some(0));
    let rejected = adm["data"]["run_id"].as_str().unwrap().to_string();
    let (code, _, _) = apollo(&root, &["wait", &rejected]).await;
    assert_eq!(code, Some(7));
    let (_, shown, _) = apollo(&root, &["show", &rejected]).await;
    assert_eq!(shown["data"]["outcome"]["reason"], "review_rejected");
    assert!(shown["data"]["workflow"]["published"].is_null());
    svc.shutdown().await.unwrap();

    // The published receipt reopens through a restarted runner.
    let svc = start(&root, &scope, true).await;
    let (code, again, _) = apollo(&root, &["show", &run]).await;
    assert_eq!(code, Some(0));
    assert_eq!(again["data"]["workflow"], *wf);
    svc.shutdown().await.unwrap();
}

#[tokio::test]
async fn cli_reviewed_report_without_step_adapters_exits_5() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("data");
    let scope = scope(dir.path());
    let svc = start(&root, &scope, false).await;
    let (code, caps, _) = apollo(&root, &["capabilities"]).await;
    assert_eq!(code, Some(0));
    assert!(caps["data"]["features"]["reviewed_report"].is_null());
    let (code, err, _) = apollo(&root, &submit("off", "Summarize", "q4.md")).await;
    assert_eq!(code, Some(5), "{err}");
    svc.shutdown().await.unwrap();
}
