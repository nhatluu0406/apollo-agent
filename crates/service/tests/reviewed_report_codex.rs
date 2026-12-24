#![cfg(windows)]
//! WF1.2a: reviewed reports through the production `cli:codex` step adapter
//! (`contracts/v1/workflows.md` section 6.1a).
//!
//! The service runs the real `CodexCliAdapter` for both steps: the readiness probe, the
//! dispatch gate with the personal-use table rule (execution 4.3.9a), Job Object supervision
//! and `codex exec` with each step's strict schema. The process on the other side is the
//! synthetic `apollo-codex-fixture`, which reports a real `codex-cli` version and is trusted
//! only through the test-only image pin and a synthetic table entry. No real Codex binary,
//! account or network is used.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use apollo_client::{ApiClient, ClientError};
use apollo_core::documents::{CollectionRole, SelectMode, SelectWorkspace, WorkspaceTarget};
use apollo_core::execution::{
    AdapterKind, ExecutionSelection, PutDestinationApproval, PutExecutionProfile,
};
use apollo_core::sources::sha256_hex;
use apollo_core::wire::{RunState, Snapshot, Submit};
use apollo_core::workflows::{
    ReportTarget, ReviewedReportRun, ReviewedReportSelection, SpendBound, StepState,
    WorkflowSelection,
};
use apollo_service::bootstrap::{start_service_with_metrics, ListenerMetrics, RunningService};
use apollo_service::execution::cli_boundary::{
    QualifiedBuild, HOST_CLASS, SYNTHETIC_FIXTURE_EVIDENCE,
};
use apollo_service::execution::codex::{
    CodexCliAdapter, CodexCliConfig, ACCOUNT_CLASS, BOUNDARY_REVISION,
};
use apollo_service::execution::{AdapterRegistry, ExecutionRuntime};
use apollo_service::executor::ExecutorConfig;
use apollo_service::reviewed_report::ReportStepRegistry;
use uuid::Uuid;

const CODEX: AdapterKind = AdapterKind::CliCodex;
const PROJECT: &str = "vendor";
const OCT: &str = "terms-october";
const NOV: &str = "terms-november";
const WRITER: &str = "writer";
const REVIEWER: &str = "reviewer";
const REAL_VERSION: &str = "codex-cli 0.172.0";
const OCT_MD: &str = "# Vendor terms, October\n\nUnit price: 12 EUR\nDelivery time: 10 days\nSupport: business hours\n";
const NOV_MD: &str = "# Vendor terms, November\n\nUnit price: 14 EUR\nDelivery time: 7 days\nSupport: business hours\n";

struct Fixture {
    bin: PathBuf,
    exe: PathBuf,
    codex_home: PathBuf,
    user_profile: PathBuf,
    policy_dir: PathBuf,
    pin: String,
}

impl Fixture {
    fn install(base: &Path) -> Self {
        let bin = base.join("codex-bin");
        std::fs::create_dir_all(&bin).unwrap();
        let exe = bin.join("codex.exe");
        std::fs::copy(env!("CARGO_BIN_EXE_apollo-codex-fixture"), &exe).unwrap();
        let codex_home = base.join("codex-home");
        std::fs::create_dir_all(&codex_home).unwrap();
        std::fs::write(codex_home.join("config.toml"), b"model = \"fixture\"\n").unwrap();
        let user_profile = base.join("user-profile");
        std::fs::create_dir_all(&user_profile).unwrap();
        let pin = sha256_hex(&std::fs::read(&exe).unwrap());
        let fixture = Self {
            bin,
            exe,
            codex_home,
            user_profile,
            policy_dir: base.join("program-data").join("OpenAI").join("Codex"),
            pin,
        };
        fixture.scenario("ok");
        fixture
    }

    fn scenario(&self, scenario: &str) {
        std::fs::write(
            self.bin.join("fixture.conf"),
            format!("scenario={scenario}\nsigned_in=true\naccount=fixture-account-a\nversion={REAL_VERSION}\n"),
        )
        .unwrap();
    }

    fn config(&self) -> CodexCliConfig {
        CodexCliConfig {
            executable: Some(self.exe.clone()),
            codex_home: Some(self.codex_home.clone()),
            user_profile: Some(self.user_profile.clone()),
            managed_policy_dir: Some(self.policy_dir.clone()),
            policy_registry: Vec::new(),
            qualified_fixture_image_sha256: Some(self.pin.clone()),
        }
    }

    fn logs(&self, prefix: &str) -> Vec<String> {
        let mut out: Vec<(std::time::SystemTime, String)> = std::fs::read_dir(self.bin.join("log"))
            .map(|rd| {
                rd.filter_map(Result::ok)
                    .filter(|e| e.file_name().to_string_lossy().starts_with(prefix))
                    .filter_map(|e| {
                        let modified = e.metadata().ok()?.modified().ok()?;
                        Some((modified, std::fs::read_to_string(e.path()).ok()?))
                    })
                    .collect()
            })
            .unwrap_or_default();
        out.sort_by_key(|(t, _)| *t);
        out.into_iter().map(|(_, text)| text).collect()
    }

    fn exec_count(&self) -> usize {
        self.logs("exec-").len()
    }

    fn entry(&self) -> QualifiedBuild {
        QualifiedBuild {
            adapter_kind: CODEX,
            version: "0.172.0".to_string(),
            image_sha256: self.pin.clone(),
            boundary_revision: BOUNDARY_REVISION.to_string(),
            host_class: HOST_CLASS.to_string(),
            account_class: ACCOUNT_CLASS.to_string(),
            evidence_record: SYNTHETIC_FIXTURE_EVIDENCE.to_string(),
            probe_to_spawn_binding_accepted: None,
            server_managed_excluded: None,
        }
    }
}

struct Rig {
    _dir: tempfile::TempDir,
    data: PathBuf,
    fixture: Fixture,
    adapter: Arc<CodexCliAdapter>,
    svc: Option<RunningService>,
    client: ApiClient,
}

fn canon(p: &Path) -> PathBuf {
    let c = std::fs::canonicalize(p).unwrap();
    PathBuf::from(c.to_string_lossy().trim_start_matches(r"\\?\").to_string())
}

fn metrics(adapter: &Arc<CodexCliAdapter>) -> ListenerMetrics {
    let mut adapters = AdapterRegistry::default();
    adapters.register(adapter.clone());
    let mut report_steps = ReportStepRegistry::default();
    report_steps.register(adapter.clone());
    ListenerMetrics {
        executor_config: ExecutorConfig {
            execution: ExecutionRuntime {
                adapters,
                barriers: None,
            },
            report_steps,
            ..ExecutorConfig::default()
        },
        ..ListenerMetrics::default()
    }
}

fn profile(role: &str, model: &str) -> PutExecutionProfile {
    PutExecutionProfile {
        adapter_kind: CODEX,
        display_name: Some(format!("Codex {role}")),
        role_label: Some(role.to_string()),
        connection_id: None,
        requested_model: Some(model.to_string()),
        budget_scope: None,
        bounds: None,
        enabled: None,
    }
}

impl Rig {
    async fn start(qualified: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let protected = dir.path().join("root");
        apollo_client::profile::win::create_protected_directory(&protected).unwrap();
        let base = canon(&protected);
        let data = base.join("data");
        let scope = base.join("scope");
        std::fs::create_dir_all(&scope).unwrap();
        std::fs::write(scope.join("october.md"), OCT_MD).unwrap();
        std::fs::write(scope.join("november.md"), NOV_MD).unwrap();
        let fixture = Fixture::install(&base);
        let adapter = Arc::new(CodexCliAdapter::new(fixture.config()));
        adapter.set_synthetic_provenance(&fixture.pin);
        adapter.table().replace_fixture_entries(if qualified {
            vec![fixture.entry()]
        } else {
            Vec::new()
        });
        let svc = start_service_with_metrics(&data, metrics(&adapter))
            .await
            .unwrap();
        svc.store
            .register_fixture_project_with_scope(PROJECT, &scope)
            .unwrap();
        for (id, file) in [(OCT, "october.md"), (NOV, "november.md")] {
            svc.store
                .register_fixture_source(PROJECT, id, Some(file))
                .unwrap();
        }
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
        let client = ApiClient::connect(&data).await.unwrap();
        let rig = Self {
            _dir: dir,
            data,
            fixture,
            adapter,
            svc: Some(svc),
            client,
        };
        for (id, role, model) in [
            (WRITER, "Writer", "gpt-6-luna"),
            (REVIEWER, "Reviewer", "gpt-6-luna"),
        ] {
            rig.client
                .put_execution_profile(id, &profile(role, model))
                .await
                .unwrap();
        }
        rig.client
            .set_destination_approval(
                PROJECT,
                CODEX.canonical_destination(),
                &PutDestinationApproval {
                    approved: true,
                    data_controls_note: Some("synthetic fixture only".into()),
                },
            )
            .await
            .unwrap();
        rig.probe().await;
        rig
    }

    async fn probe(&self) {
        for id in [WRITER, REVIEWER] {
            self.client.probe_profile(id).await.unwrap();
        }
    }

    fn svc(&self) -> &RunningService {
        self.svc.as_ref().unwrap()
    }

    async fn submit(&self, key: &str, goal: &str, path: &str) -> Result<Uuid, ClientError> {
        self.client
            .submit_task_workflow(
                key,
                &Submit {
                    project_id: PROJECT.into(),
                    goal: goal.into(),
                    source_ids: vec![OCT.into(), NOV.into()],
                },
                &WorkflowSelection::ReviewedReport(ReviewedReportSelection {
                    writer: ExecutionSelection {
                        profile_id: WRITER.into(),
                        profile_revision: None,
                    },
                    reviewer: ExecutionSelection {
                        profile_id: REVIEWER.into(),
                        profile_revision: None,
                    },
                    report: ReportTarget {
                        path: path.into(),
                        slug: None,
                    },
                    spend: SpendBound {
                        max_cost_micros_usd: None,
                        max_total_tokens: None,
                        max_requests: 2,
                    },
                }),
            )
            .await
            .map(|env| env.data.run_id)
    }

    async fn finish(&self, run_id: Uuid) -> (Snapshot, ReviewedReportRun) {
        let snap = self.client.wait_for_run(run_id).await.expect("wait");
        let snap = self.client.get_run(snap.run_id).await.unwrap().data;
        let wf = serde_json::from_value(snap.extra.get("workflow").cloned().unwrap()).unwrap();
        (snap, wf)
    }

    async fn run(&self, key: &str, goal: &str, path: &str) -> (Snapshot, ReviewedReportRun) {
        let run_id = self.submit(key, goal, path).await.expect("admit");
        self.finish(run_id).await
    }

    fn report_count(&self) -> usize {
        let ws = &self.svc().workspaces;
        ws.list_collections()
            .unwrap()
            .items
            .into_iter()
            .find(|c| c.role == CollectionRole::Reports)
            .map_or(0, |c| {
                ws.list_documents(c.collection_id, None, None, None)
                    .unwrap()
                    .items
                    .len()
            })
    }

    fn report_text(&self, wf: &ReviewedReportRun) -> String {
        let published = wf.published.clone().expect("published revision");
        let content = self
            .svc()
            .workspaces
            .content(published.document_id, published.revision, None)
            .unwrap();
        assert_eq!(content.sha256, published.sha256);
        use base64::Engine as _;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(&content.bytes)
            .unwrap();
        String::from_utf8(bytes).unwrap()
    }

    fn work_dirs(&self) -> usize {
        std::fs::read_dir(self.data.join("tmp"))
            .map(|rd| {
                rd.filter_map(Result::ok)
                    .filter(|e| e.file_name().to_string_lossy().starts_with("exec-"))
                    .count()
            })
            .unwrap_or(0)
    }

    async fn restart(&mut self) {
        if let Some(svc) = self.svc.take() {
            svc.shutdown().await.unwrap();
        }
        let svc = start_service_with_metrics(&self.data, metrics(&self.adapter))
            .await
            .unwrap();
        self.svc = Some(svc);
        self.client = ApiClient::connect(&self.data).await.unwrap();
        self.probe().await;
    }

    async fn shutdown(mut self) {
        if let Some(svc) = self.svc.take() {
            svc.shutdown().await.unwrap();
        }
    }
}

fn reason(snap: &Snapshot) -> Option<String> {
    snap.outcome.as_ref().and_then(|o| o.reason.clone())
}

async fn wait_until(what: &str, mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !f() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn codex_writer_and_reviewer_publish_the_goal_specific_report_and_reopen_it() {
    let mut rig = Rig::start(true).await;
    let caps = rig
        .client
        .capabilities(rig.client.negotiated_version())
        .await
        .unwrap()
        .data;
    assert_eq!(caps.features.get("reviewed_report"), Some(&true));

    let (snap, wf) = rig
        .run("price", "Summarize the unit price change", "price.md")
        .await;
    assert_eq!(snap.state, RunState::Succeeded, "{:?}", snap.outcome);
    assert!(
        wf.checks.iter().all(|c| c.status == "passed"),
        "{:?}",
        wf.checks
    );
    let price = rig.report_text(&wf);
    assert!(
        price.starts_with("# Report: Summarize the unit price change\n"),
        "{price}"
    );
    assert!(price.contains("Unit price: 12 EUR") && price.contains("Unit price: 14 EUR"));
    assert!(!price.contains("Delivery time"), "{price}");

    // Two turns, one per step, each in the run's isolated directory, then removed.
    assert_eq!(rig.fixture.exec_count(), 2);
    assert_eq!(rig.work_dirs(), 0);
    let prompts = rig.fixture.logs("prompt-");
    assert_eq!(prompts.len(), 2);
    assert!(prompts[0].starts_with("You are the Writer step"));
    assert!(prompts[0].contains("\nRole: Writer\n"));
    assert!(prompts[0].contains("3| Unit price: 12 EUR\n"));
    assert!(prompts[1].starts_with("You are the independent Reviewer step"));
    assert!(prompts[1].contains("\nRole: Reviewer\n"));
    // The Reviewer saw the exact revision that was published.
    let published = wf.published.clone().unwrap();
    assert!(prompts[1].contains(&format!("\"draft_sha256\":\"{}\"", published.sha256)));
    let execs = rig.fixture.logs("exec-");
    for exec in &execs {
        assert!(exec.contains("\narg=-m\narg=gpt-6-luna\n"), "{exec}");
        assert!(!exec.contains("violation="), "{exec}");
    }

    // A different goal changes the report.
    let (snap, wf2) = rig
        .run(
            "delivery",
            "Summarize the delivery time change",
            "delivery.md",
        )
        .await;
    assert_eq!(snap.state, RunState::Succeeded, "{:?}", snap.outcome);
    let delivery = rig.report_text(&wf2);
    assert!(
        delivery.contains("Delivery time: 10 days") && delivery.contains("Delivery time: 7 days")
    );
    assert!(!delivery.contains("Unit price"), "{delivery}");
    assert_eq!(rig.report_count(), 2);

    // The exact r1 reopens after a restart.
    rig.restart().await;
    assert_eq!(rig.report_text(&wf), price);
    let reopened = rig.client.get_run(snap.run_id).await.unwrap().data;
    assert_eq!(reopened.state, RunState::Succeeded);
    rig.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn rejections_bad_citations_and_tool_calls_publish_nothing() {
    let rig = Rig::start(true).await;
    for (scenario, reason_code, execs, review_state) in [
        ("reject", "review_rejected", 2, StepState::Succeeded),
        ("fake_approve", "review_invalid", 2, StepState::Succeeded),
        ("bad_citation", "citation_invalid", 1, StepState::Skipped),
        ("tool_call", "tool_call_rejected", 1, StepState::Skipped),
        ("bad_json", "output_invalid", 1, StepState::Skipped),
    ] {
        rig.fixture.scenario(scenario);
        let before = rig.fixture.exec_count();
        let (snap, wf) = rig
            .run(
                scenario,
                "Summarize the unit price change",
                &format!("{scenario}.md"),
            )
            .await;
        assert_eq!(
            snap.state,
            RunState::Failed,
            "{scenario}: {:?}",
            snap.outcome
        );
        assert_eq!(reason(&snap).as_deref(), Some(reason_code), "{scenario}");
        assert!(wf.published.is_none(), "{scenario}");
        assert_eq!(wf.steps[1].state, review_state, "{scenario}");
        assert_eq!(
            rig.fixture.exec_count() - before,
            execs,
            "{scenario}: no retry"
        );
        assert!(
            snap.outcome.as_ref().unwrap().report.is_none(),
            "{scenario}"
        );
    }
    assert_eq!(rig.report_count(), 0);
    assert_eq!(rig.work_dirs(), 0);
    rig.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stop_and_revocation_settle_without_a_revision() {
    let rig = Rig::start(true).await;

    // Stop while the Writer's process is running: the tree is torn down, nothing is published.
    rig.fixture.scenario("hold");
    let run_id = rig
        .submit("stop", "Summarize the unit price change", "stop.md")
        .await
        .unwrap();
    let fixture_logs = rig.fixture.bin.join("log");
    wait_until("writer exec", || {
        std::fs::read_dir(&fixture_logs).is_ok_and(|rd| {
            rd.filter_map(Result::ok)
                .any(|e| e.file_name().to_string_lossy().starts_with("exec-"))
        })
    })
    .await;
    rig.client.stop_run(run_id).await.unwrap();
    let (snap, wf) = rig.finish(run_id).await;
    assert_eq!(snap.state, RunState::Cancelled, "{:?}", snap.outcome);
    assert_eq!(wf.steps[0].state, StepState::Cancelled);
    assert!(wf.published.is_none());
    assert!(rig.adapter.active_pids(run_id).is_empty());

    // A source grant revoked while the Writer runs: its output is discarded.
    let before = rig.fixture.exec_count();
    let run_id = rig
        .submit("revoke", "Summarize the unit price change", "revoke.md")
        .await
        .unwrap();
    wait_until("second writer exec", || rig.fixture.exec_count() > before).await;
    rig.svc().store.revoke_fixture_source(PROJECT, NOV).unwrap();
    let (snap, wf) = rig.finish(run_id).await;
    assert_eq!(
        reason(&snap).as_deref(),
        Some("grant_revoked"),
        "{:?}",
        snap.outcome
    );
    assert!(wf.published.is_none());
    assert_eq!(rig.report_count(), 0);
    assert_eq!(rig.work_dirs(), 0);
    rig.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unqualified_codex_build_is_listed_but_starts_no_turn() {
    let rig = Rig::start(false).await;
    let caps = rig
        .client
        .capabilities(rig.client.negotiated_version())
        .await
        .unwrap()
        .data;
    assert_eq!(caps.features.get("reviewed_report"), Some(&true));
    let err = rig
        .submit("blocked", "Summarize the unit price change", "blocked.md")
        .await
        .unwrap_err();
    assert_eq!(err.code(), "control_unverified", "{err:?}");
    assert_eq!(rig.fixture.exec_count(), 0);
    assert_eq!(rig.adapter.dispatch_count(), 0);
    assert_eq!(rig.report_count(), 0);
    rig.shutdown().await;
}
