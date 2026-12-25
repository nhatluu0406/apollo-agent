//! WF1.2 offline through the production Desktop UI: the reviewed report journey against a real
//! runner whose two step adapters are deterministic test fixtures. Home picks the workflow, the
//! Writer and the Reviewer, both steps are observed, the exact r1 and its cited notes open, and the
//! same result reopens by identity after a runner restart and after the note's path is reused. A
//! rejected review, a lost grant during the Writer step and a disabled profile publish nothing, and
//! Compare notes still works. No provider, network or external process is used.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};

use apollo_core::execution::{
    AdapterKind, MeasurementStatus, ResolvedIdentity, UsageAmounts, UsageObservation,
};
use apollo_core::sources::sha256_hex;
use apollo_core::workflows::{
    ClaimJudgement, DraftCitation, Finding, ReviewVerdict, StepName, Support, Verdict, WriterDraft,
};
use apollo_desktop::{shell, Bridge};
use apollo_service::bootstrap::start_service_with_metrics;
use apollo_service::execution::{AdapterRegistry, DispatchError, ExecutionRuntime, FakeAdapter};
use apollo_service::executor::ExecutorConfig;
use apollo_service::reviewed_report::{
    ReportStepAdapter, ReportStepRegistry, StepOutput, StepRequest,
};
use apollo_service::store::exec::ProfileInput;
use serde_json::{json, Value};

use crate::decisions::{go, headline, show, wait_state};
use crate::page::{attach, with_bridge, Page, Scenario};
use crate::results::content_state;
use crate::scenarios::{attempt_shown, ready, stage_with, type_goal, type_goal_only, Sent};
use crate::ui::{english, Ui};

pub const ALL: &[Scenario] = &[
    ("wf12_reviewed_report_journey_through_home", journey),
    (
        "wf12c_first_request_sets_up_agents_and_files_the_report",
        first_request,
    ),
    (
        "wf12c_setup_probes_the_production_codex_adapter",
        production_setup,
    ),
];

const WRITER: AdapterKind = AdapterKind::CliCodex;
const REVIEWER: AdapterKind = AdapterKind::CliClaude;
const REVIEWER_NAME: &str =
    "Claude reviewer for the quarterly retention and transport policy comparison";

/// What the fixture steps do next: approve or reject, and whether the Writer waits for release.
#[derive(Default)]
struct Control {
    reject: AtomicBool,
    hold: AtomicBool,
    entered: AtomicBool,
    released: Mutex<bool>,
    cv: Condvar,
}

impl Control {
    fn wait_released(&self) {
        self.entered.store(true, Ordering::SeqCst);
        let mut released = self.released.lock().unwrap();
        while !*released {
            released = self.cv.wait(released).unwrap();
        }
    }

    fn release(&self) {
        *self.released.lock().unwrap() = true;
        self.cv.notify_all();
    }
}

struct Step(AdapterKind, Arc<Control>);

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
            StepName::Write => {
                if self.1.hold.load(Ordering::SeqCst) {
                    self.1.wait_released();
                }
                // The first line of the first note, whatever order the notes were sent in.
                let first = &request.sources[0];
                let line = String::from_utf8_lossy(&first.bytes)
                    .lines()
                    .next()
                    .unwrap()
                    .to_string();
                serde_json::to_vec(&WriterDraft {
                    title: "Retention".into(),
                    findings: vec![Finding {
                        claim_id: "c1".into(),
                        text: "Retention grew to 90 days".into(),
                        citations: vec!["s1".into()],
                    }],
                    citations: vec![DraftCitation {
                        citation_id: "s1".into(),
                        ref_id: first.ref_id,
                        line_start: 1,
                        line_end: 1,
                        excerpt: line,
                    }],
                })
            }
            StepName::Review => {
                let reject = self.1.reject.load(Ordering::SeqCst);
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

/// The test-only executor: fake readiness adapters and the two fixture step adapters.
fn executor(control: &Arc<Control>) -> ExecutorConfig {
    let mut adapters = AdapterRegistry::default();
    adapters.register(FakeAdapter::new(WRITER));
    adapters.register(FakeAdapter::new(REVIEWER));
    let mut report_steps = ReportStepRegistry::default();
    report_steps.register(Arc::new(Step(WRITER, control.clone())));
    report_steps.register(Arc::new(Step(REVIEWER, control.clone())));
    ExecutorConfig {
        execution: ExecutionRuntime {
            adapters,
            barriers: None,
        },
        report_steps,
        ..ExecutorConfig::default()
    }
}

fn profile(id: &str, kind: AdapterKind, name: &str, enabled: bool) -> ProfileInput {
    let mut input = ProfileInput::new(id, kind);
    input.display_name = name.into();
    input.enabled = enabled;
    input
}

fn type_in(ui: &Ui, key: &str, text: &str) {
    ui.eval(&format!(
        "(() => {{ const f = document.querySelector('[data-k=\"{key}\"]'); f.value = {}; f.dispatchEvent(new Event('input', {{ bubbles: true }})); f.dispatchEvent(new Event('change', {{ bubbles: true }})); }})()",
        json!(text)
    ));
}

fn choose(ui: &Ui, key: &str, value: &str) {
    ui.wait(&format!(
        "document.querySelector('[data-k=\"{key}\"] option[value=\"{value}\"]:not([disabled])')"
    ));
    ui.eval(&format!(
        "(() => {{ const s = document.querySelector('[data-k=\"{key}\"]'); s.value = '{value}'; s.dispatchEvent(new Event('change', {{ bubbles: true }})); }})()"
    ));
    ui.wait(&format!(
        "document.querySelector('[data-k=\"{key}\"]').value === '{value}'"
    ));
}

/// Home with a reviewed report draft naming `old` then `new`, the two profiles and `path`.
fn compose(ui: &Ui, goal: &str, path: &str) {
    go(ui, "#/home");
    ready(ui);
    ui.wait("document.querySelector('[data-k=\"workflow-reviewed_report\"]')");
    if ui.text("document.querySelector('[data-k=\"workflow-reviewed_report\"]').getAttribute('aria-pressed')") != "true" {
        ui.click("workflow-reviewed_report");
    }
    // The send order is the order of choice.
    ui.eval(
        "['old', 'new'].forEach((id) => { const e = document.querySelector(`[data-k=\"source-${id}\"]`); if (e && e.checked) e.click(); });
         ['old', 'new'].forEach((id) => { const e = document.querySelector(`[data-k=\"source-${id}\"]`); if (e && !e.checked) e.click(); })",
    );
    type_goal_only(ui, goal);
    choose(ui, "report-writer", "writer");
    choose(ui, "report-reviewer", "reviewer");
    type_in(ui, "report-path", path);
}

fn send(ui: &Ui) {
    ui.wait("!document.querySelector('[data-k=\"send\"]').disabled");
    ui.click("send");
}

fn steps(ui: &Ui) -> Value {
    ui.eval("[...document.querySelectorAll('[data-section=\"report-steps\"] [data-step]')].map((s) => s.dataset.step + ':' + s.dataset.stepState)")
}

fn summaries(sent: &Sent, client: &apollo_client::connect::ApiClient) -> usize {
    sent.handle
        .block_on(client.list_run_summaries("limit=100"))
        .unwrap()
        .data
        .items
        .len()
}

/// The exact report and each cited note open from the attempt with the published digests.
fn open_exact(ui: &Ui, run: &str, snapshot: &Value) {
    let report = &snapshot["outcome"]["report"];
    let published = &snapshot["workflow"]["published"];
    assert_eq!(report["sha256"], published["sha256"], "{snapshot}");
    go(
        ui,
        &format!("#/runs/{run}/report/{}", report["ref_id"].as_str().unwrap()),
    );
    content_state(ui, "ready");
    assert_eq!(
        ui.text("document.querySelector('[data-content-sha256]').dataset.contentSha256"),
        published["sha256"].as_str().unwrap()
    );
    assert!(ui
        .text("document.querySelector('article[data-content-body]').textContent")
        .contains("Retention grew to 90 days"));
    let evidence = snapshot["outcome"]["evidence"].as_array().unwrap();
    assert_eq!(evidence.len(), 3, "two pinned notes and the verdict");
    for item in evidence {
        go(
            ui,
            &format!("#/runs/{run}/evidence/{}", item["ref_id"].as_str().unwrap()),
        );
        content_state(ui, "ready");
        assert_eq!(
            ui.text("document.querySelector('[data-content-sha256]').dataset.contentSha256"),
            item["sha256"].as_str().unwrap()
        );
    }
}

fn journey(dir: &Path) {
    let control = Arc::new(Control::default());
    let stage = stage_with(dir, executor(&control));
    let restart = stage.restart_metrics_with(executor(&control));
    let scope: PathBuf = dir.join("T\u{e0}i li\u{1ec7}u");
    let store = stage.service.store.clone();
    stage.runtime.block_on(async {
        store
            .exec_put_profile(&profile("writer", WRITER, "Writer profile", true))
            .unwrap();
        store
            .exec_put_profile(&profile("reviewer", REVIEWER, REVIEWER_NAME, true))
            .unwrap();
        for kind in [WRITER, REVIEWER] {
            store
                .exec_set_destination_approval("policies", kind.canonical_destination(), true, None)
                .unwrap();
        }
        for id in ["writer", "reviewer"] {
            stage.client.probe_profile(id).await.unwrap();
        }
    });
    let sent = stage.sent();
    let root = stage.root.clone();
    let runtime = stage.runtime;
    let client = stage.client;
    let generation = runtime.block_on(attach(&root));
    let discovery = generation.client.discovery();
    let runner = Arc::new(Mutex::new(Some(stage.service)));
    let held = runner.clone();
    with_bridge(
        &root.clone(),
        shell::context(),
        Bridge::new(generation),
        move |page: Page| {
            let ui = Ui(&page);
            ready(&ui);
            english(&ui);

            // 1. Two eligible profiles; both steps are observed while the Writer is held.
            control.hold.store(true, Ordering::SeqCst);
            compose(&ui, "Review the retention change", "retention.md");
            send(&ui);
            let (run, _) = attempt_shown(&ui);
            ui.wait("document.querySelector('[data-step=\"write\"][data-step-state=\"running\"]')");
            assert_eq!(steps(&ui), json!(["write:running", "review:pending"]));
            // Home names the agent that works, from the run summary (api-cli "Run progress").
            ui.eval("location.hash = '#/home'");
            let row = format!("document.querySelector('[data-section=\"running\"] [data-run=\"{run}\"] [data-progress=\"write\"][data-progress-state=\"running\"]')");
            ui.wait(&row);
            assert_eq!(
                ui.text(&format!("{row}.innerText")),
                "Writer Writer profile: Working"
            );
            assert_eq!(
                ui.eval(&format!("!!document.querySelector('[data-section=\"running\"] [data-run=\"{run}\"]').closest('li').querySelector('[data-k=\"stop-{run}\"]:not([disabled])')")),
                true,
                "Stop beside the running row"
            );
            ui.eval(&format!("location.hash = '#/chat/{run}'"));
            ui.wait("document.querySelector('[data-step=\"write\"][data-step-state=\"running\"]')");
            control.hold.store(false, Ordering::SeqCst);
            control.release();
            wait_state(&ui, "succeeded");
            ui.wait(
                "document.querySelector('[data-section=\"report-steps\"] [data-published=\"1\"]')",
            );
            assert_eq!(steps(&ui), json!(["write:succeeded", "review:succeeded"]));
            let text =
                ui.text("document.querySelector('[data-section=\"report-steps\"]').innerText");
            assert!(
                text.contains("Saved in Reports as retention.md, revision 1."),
                "{text}"
            );
            let snapshot = show(&sent, &client, &run);
            assert_eq!(snapshot["workflow"]["steps"][0]["profile_id"], "writer");
            assert_eq!(snapshot["workflow"]["steps"][1]["profile_id"], "reviewer");
            assert!(snapshot["workflow"]["steps"][1]["consumes"].is_object());
            open_exact(&ui, &run, &snapshot);

            // 2. Compare notes, chosen explicitly, still verifies a comparison and says so.
            go(&ui, "#/home");
            ready(&ui);
            ui.click("workflow-comparison");
            ui.wait("!document.querySelector('[data-report]')");
            type_goal(&ui, "Compare the retention notes");
            send(&ui);
            let (comparison, _) = attempt_shown(&ui);
            wait_state(&ui, "succeeded");
            assert!(
                headline(&ui).starts_with("Comparison checked"),
                "{}",
                headline(&ui)
            );
            assert!(show(&sent, &client, &comparison)["workflow"].is_null());
            assert_eq!(
                ui.eval("!!document.querySelector('[data-section=\"report-steps\"]')"),
                false
            );

            // 3. Restart, and the note path now holds other bytes: the same r1 reopens by identity.
            let service = held.lock().unwrap().take().unwrap();
            sent.handle.block_on(service.shutdown()).unwrap();
            ui.wait("document.querySelector('[data-connection=\"disconnected\"]')");
            std::fs::write(scope.join("new.md"), "# Policy v3\n\nRetention: 120 days\n").unwrap();
            let service = sent
                .handle
                .block_on(start_service_with_metrics(&root, restart))
                .unwrap();
            *held.lock().unwrap() = Some(service);
            ui.wait("!document.querySelector('[data-connection], [data-banner]')");
            let client = sent.handle.block_on(attach(&root)).client;
            let after = show(&sent, &client, &run);
            assert_eq!(after["workflow"], snapshot["workflow"]);
            assert_eq!(after["outcome"]["report"], snapshot["outcome"]["report"]);
            go(&ui, &format!("#/chat/{run}"));
            ui.wait(
                "document.querySelector('[data-section=\"report-steps\"] [data-published=\"1\"]')",
            );
            open_exact(&ui, &run, &after);

            // 4. The same report name is refused at admission and nothing new is listed.
            let listed = summaries(&sent, &client);
            compose(&ui, "Review it again", "retention.md");
            send(&ui);
            ui.wait("document.querySelector('[data-error=\"path_occupied\"]')");
            assert_eq!(
                ui.text("document.querySelector('[data-k=\"goal\"]').value"),
                "Review it again"
            );
            assert_eq!(
                summaries(&sent, &client),
                listed,
                "a refusal admits nothing"
            );

            // 5. A rejected review publishes nothing: the same name is still free afterwards.
            control.reject.store(true, Ordering::SeqCst);
            compose(&ui, "Review and reject", "rejected.md");
            send(&ui);
            let (rejected, _) = attempt_shown(&ui);
            wait_state(&ui, "failed");
            ui.wait("document.querySelector('[data-section=\"outcome\"] [data-reason=\"review_rejected\"]')");
            ui.wait("document.querySelector('[data-section=\"report-steps\"] [data-published=\"none\"]')");
            let failed = show(&sent, &client, &rejected);
            assert!(failed["workflow"]["published"].is_null(), "{failed}");
            assert!(failed["outcome"]["report"].is_null(), "{failed}");
            control.reject.store(false, Ordering::SeqCst);
            compose(&ui, "Review and approve", "rejected.md");
            send(&ui);
            let (approved, _) = attempt_shown(&ui);
            wait_state(&ui, "succeeded");
            assert_eq!(
                show(&sent, &client, &approved)["workflow"]["published"]["revision"],
                1
            );

            // 6. A profile turned off after it was shown: Send rechecks the list and sends nothing.
            compose(&ui, "Review with a stale choice", "stale.md");
            let posts = sent.posts();
            let store = held.lock().unwrap().as_ref().unwrap().store.clone();
            store
                .exec_put_profile(&profile("reviewer", REVIEWER, REVIEWER_NAME, false))
                .unwrap();
            send(&ui);
            ui.wait("document.querySelector('[data-error=\"profile_unavailable\"]')");
            assert_eq!(sent.posts(), posts, "nothing was sent");
            ui.wait("document.querySelector('[data-k=\"report-reviewer\"] option[value=\"reviewer\"][data-reason=\"disabled\"]')");
            store
                .exec_put_profile(&profile("reviewer", REVIEWER, REVIEWER_NAME, true))
                .unwrap();
            sent.handle
                .block_on(client.probe_profile("reviewer"))
                .unwrap();
            // Focus reads the list again, so the profile turned on meanwhile can be chosen.
            ui.eval("window.dispatchEvent(new Event('focus'))");
            ui.wait("document.querySelector('[data-k=\"report-reviewer\"] option[value=\"reviewer\"]:not([disabled])')");

            // 7. Access to a note is lost while the Writer works: nothing is published.
            control.hold.store(true, Ordering::SeqCst);
            control.entered.store(false, Ordering::SeqCst);
            *control.released.lock().unwrap() = false;
            compose(&ui, "Review while access ends", "revoked.md");
            send(&ui);
            let (revoked, _) = attempt_shown(&ui);
            while !control.entered.load(Ordering::SeqCst) {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            sent.handle
                .block_on(client.revoke_source("policies", "new"))
                .unwrap();
            control.hold.store(false, Ordering::SeqCst);
            control.release();
            let lost = loop {
                let snapshot = show(&sent, &client, &revoked);
                if snapshot["state"] == "failed" {
                    break snapshot;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            };
            assert!(lost["workflow"]["published"].is_null(), "{lost}");
            assert!(lost["outcome"]["report"].is_null(), "{lost}");
            assert_eq!(lost["outcome"]["reason"], "grant_revoked", "{lost}");
            page.assert_no_secret(&discovery);
        },
    );
    let service = runner.lock().unwrap().take().unwrap();
    runtime.block_on(service.shutdown()).unwrap();
}

/// Two Codex step fixtures behind a fake Codex execution adapter, so setup's readiness check is
/// fresh without any CLI.
fn codex_executor(control: &Arc<Control>) -> ExecutorConfig {
    let mut adapters = AdapterRegistry::default();
    adapters.register(FakeAdapter::new(WRITER));
    let mut report_steps = ReportStepRegistry::default();
    report_steps.register(Arc::new(Step(WRITER, control.clone())));
    ExecutorConfig {
        execution: ExecutionRuntime {
            adapters,
            barriers: None,
        },
        report_steps,
        ..ExecutorConfig::default()
    }
}

/// WF1.2b–d on a fresh profile: no agent yet, a plain request, one setup action that keeps the
/// request, Writer and Reviewer preselected, the report named from the request, and the saved r1
/// opened in read-only Files.
fn first_request(dir: &Path) {
    let control = Arc::new(Control::default());
    let stage = stage_with(dir, codex_executor(&control));
    let sent = stage.sent();
    let root = stage.root.clone();
    let runtime = stage.runtime;
    let client = stage.client;
    let service = stage.service;
    let generation = runtime.block_on(attach(&root));
    let discovery = generation.client.discovery();
    with_bridge(
        &root.clone(),
        shell::context(),
        Bridge::new(generation),
        move |page: Page| {
            let ui = Ui(&page);
            ready(&ui);
            english(&ui);
            type_goal_only(&ui, "Summarize the retention change");
            ui.wait(
                "document.querySelector('[data-agents=\"missing\"] [data-k=\"agents-setup\"]')",
            );
            assert!(
                ui.eval("document.querySelector('[data-k=\"send\"]').disabled") == true,
                "nothing to send with yet"
            );
            ui.click("agents-setup");
            ui.wait("document.querySelector('[data-k=\"report-writer\"]') && document.querySelector('[data-k=\"report-writer\"]').value === 'writer'");
            ui.wait("document.querySelector('[data-k=\"report-reviewer\"]').value === 'reviewer'");
            assert_eq!(
                ui.text("document.querySelector('[data-k=\"goal\"]').value"),
                "Summarize the retention change",
                "the request survives setup"
            );
            assert_eq!(
                ui.text("document.querySelector('[data-k=\"report-path\"]').placeholder"),
                "summarize-the-retention-change.md"
            );
            ui.wait("!document.querySelector('[data-k=\"send\"]').disabled");
            ui.click("send");
            let (run, _) = attempt_shown(&ui);
            wait_state(&ui, "succeeded");
            assert!(
                headline(&ui).starts_with("Verified report"),
                "{}",
                headline(&ui)
            );
            // Chat names the agent of each step and links the saved report.
            assert_eq!(
                ui.text("document.querySelector('[data-step-agent=\"writer\"]').textContent"),
                "Codex writer · writer"
            );
            ui.wait("document.querySelector('[data-k=\"report-open-file\"]')");
            let snapshot = show(&sent, &client, &run);
            assert_eq!(
                snapshot["workflow"]["report"]["path"],
                "summarize-the-retention-change.md"
            );
            assert_eq!(snapshot["workflow"]["steps"][0]["profile_id"], "writer");
            assert_eq!(snapshot["workflow"]["steps"][1]["profile_id"], "reviewer");
            let published = snapshot["workflow"]["published"].clone();

            // The rail follows the settled run instead of keeping it as running.
            ui.wait("!document.querySelector('nav, aside').innerText.includes('running')");
            // The report is listed in read-only Files and opens at its exact revision.
            ui.wait("document.querySelector('[data-k=\"nav-files\"], a[href=\"#/files\"]')");
            go(&ui, "#/files");
            ui.wait("document.querySelector('[data-collection=\"reports\"]')");
            ui.eval("document.querySelector('[data-collection=\"reports\"]').click()");
            let doc = published["document_id"].as_str().unwrap().to_string();
            ui.wait(&format!("document.querySelector('[data-row=\"f:{doc}\"]')"));
            ui.eval(&format!(
                "document.querySelector('[data-row=\"f:{doc}\"]').dispatchEvent(new MouseEvent('dblclick', {{ bubbles: true }}))"
            ));
            ui.wait(&format!(
                "document.querySelector('[data-files=\"document\"][data-document=\"{doc}\"]')"
            ));
            ui.wait("document.querySelector('[data-section=\"history\"] [data-revision=\"1\"]')");
            assert_eq!(published["revision"], 1);
            ui.wait(&format!(
                "document.querySelector('[data-k=\"rev-task-1\"][href=\"#/chat/{run}\"]')"
            ));
            assert!(
                ui.text("document.querySelector('main').innerText")
                    .contains("Summarize the retention change"),
                "the saved report is shown"
            );
            assert_eq!(
                ui.eval(
                    "!document.querySelector('[data-k=\"doc-edit\"], [data-k^=\"rev-restore-\"]')"
                ),
                true,
                "Files is read-only"
            );
            for width in [720.0, 1280.0] {
                ui.fits(width);
            }
            page.assert_no_secret(&discovery);
        },
    );
    runtime.block_on(service.shutdown()).unwrap();
}

const CODEX_FIXTURE_SOURCE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../crates/service/tests/bin/codex_fixture.rs"
);

/// The std-only Codex fixture, built with the active toolchain into `dir/codex.exe`, signed in and
/// reporting `codex-cli 0.172.0`, so the production adapter takes the real-build path. It is the
/// only transport: the adapter is the production one with its production table.
fn codex_fixture(dir: &Path) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let rustc = std::env::var_os("CARGO")
        .map(PathBuf::from)
        .and_then(|cargo| cargo.parent().map(|bin| bin.join("rustc.exe")))
        .filter(|rustc| rustc.is_file())
        .unwrap_or_else(|| PathBuf::from("rustc"));
    let exe = dir.join("codex.exe");
    let out = std::process::Command::new(rustc)
        .args(["--edition", "2021", "--crate-name", "apollo_codex_fixture"])
        .arg(CODEX_FIXTURE_SOURCE)
        .arg("-o")
        .arg(&exe)
        .output()
        .expect("run rustc");
    assert!(
        out.status.success(),
        "fixture build failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    std::fs::write(
        dir.join("fixture.conf"),
        "scenario=ok\nsigned_in=true\naccount=fixture-account-a\nversion=codex-cli 0.172.0\n",
    )
    .unwrap();
    exe
}

/// `(profile_id, adapter_kind, role_label, requested_model, blocked)` of a listed profile.
type ListedRow = (String, String, String, Option<String>, Option<String>);

/// What ordinary production does today (WF1.2c, the ZIP claim): setup through the real bridge
/// creates the two Codex profiles, both pinned to `gpt-6-luna`, and probes them with the production `cli:codex` adapter, whose
/// qualified table is empty. A `codex-cli 0.172.0` without a table entry leaves both profiles
/// blocked with `control_unverified`, the composer says the version is not qualified and keeps the
/// request, Send stays off, and the CLI ran only its read-only probes: no `exec`, so no model turn.
fn production_setup(dir: &Path) {
    use apollo_service::execution::codex::{CodexCliAdapter, CodexCliConfig};

    let fixture = dir.join("codex-fixture");
    let exe = codex_fixture(&fixture);
    let home = dir.join("codex-home");
    std::fs::create_dir_all(&home).unwrap();
    let mut config = CodexCliConfig::from_env();
    config.executable = Some(exe);
    config.codex_home = Some(home.clone());
    config.user_profile = Some(home);
    config.managed_policy_dir = Some(dir.join("no-managed-policy"));
    config.policy_registry = Vec::new();
    let codex = Arc::new(CodexCliAdapter::new(config));
    let mut adapters = AdapterRegistry::default();
    adapters.register(codex.clone());
    let mut report_steps = ReportStepRegistry::default();
    report_steps.register(codex);
    let stage = stage_with(
        dir,
        ExecutorConfig {
            execution: ExecutionRuntime {
                adapters,
                barriers: None,
            },
            report_steps,
            ..ExecutorConfig::default()
        },
    );
    let sent = stage.sent();
    let root = stage.root.clone();
    let runtime = stage.runtime;
    let client = stage.client;
    let service = stage.service;
    let generation = runtime.block_on(attach(&root));
    let discovery = generation.client.discovery();
    with_bridge(
        &root.clone(),
        shell::context(),
        Bridge::new(generation),
        move |page: Page| {
            let ui = Ui(&page);
            ready(&ui);
            english(&ui);
            type_goal_only(&ui, "Summarize the retention change");
            ui.wait(
                "document.querySelector('[data-agents=\"missing\"] [data-k=\"agents-setup\"]')",
            );
            ui.click("agents-setup");
            ui.wait("document.querySelector('[data-agents=\"not-ready\"] [data-agents-hint=\"unqualified\"]')");
            let text = ui.text("document.querySelector('[data-agents=\"not-ready\"] [data-agents-hint=\"unqualified\"]').innerText");
            assert!(
                text.contains("not qualified for Apollo yet")
                    && text.contains("Your request is kept"),
                "{text}"
            );
            assert_eq!(
                ui.text("document.querySelector('[data-k=\"goal\"]').value"),
                "Summarize the retention change",
                "the request survives setup"
            );
            assert_eq!(
                ui.eval("document.querySelector('[data-k=\"send\"]').disabled"),
                true,
                "an unverified agent is never offered"
            );

            // The two profiles setup made, as the runner lists them after the real probe.
            let listed = sent
                .handle
                .block_on(client.list_execution_profiles())
                .unwrap()
                .data;
            let mut seen: Vec<ListedRow> = listed
                .items
                .iter()
                .map(|item| {
                    let p = &item.profile;
                    (
                        p.profile_id.clone(),
                        p.adapter_kind.as_str().to_string(),
                        p.role_label.clone(),
                        p.requested_model.clone(),
                        item.blocked.clone(),
                    )
                })
                .collect();
            seen.sort();
            assert_eq!(
                seen,
                vec![
                    (
                        "reviewer".into(),
                        "cli:codex".into(),
                        "Reviewer".into(),
                        Some("gpt-6-luna".into()),
                        Some("control_unverified".into())
                    ),
                    (
                        "writer".into(),
                        "cli:codex".into(),
                        "Writer".into(),
                        Some("gpt-6-luna".into()),
                        Some("control_unverified".into())
                    ),
                ],
                "two Codex profiles pinned to the R1 model, both blocked as unverified by the empty table"
            );

            // Only read-only probes reached the CLI.
            let modes: Vec<String> = std::fs::read_dir(fixture.join("log"))
                .unwrap()
                .filter_map(Result::ok)
                .map(|e| {
                    e.file_name()
                        .to_string_lossy()
                        .split('-')
                        .next()
                        .unwrap_or("")
                        .to_string()
                })
                .collect();
            assert!(!modes.is_empty(), "the probe ran the fixture");
            assert!(
                modes.iter().all(|m| m == "version" || m == "login"),
                "{modes:?}"
            );
            page.assert_no_secret(&discovery);
        },
    );
    runtime.block_on(service.shutdown()).unwrap();
}
