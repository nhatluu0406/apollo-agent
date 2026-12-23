//! WF1.2 offline: a reviewed report requested through the bridge, against a real runner in this
//! process whose step adapters are fixtures. The exact result and its evidence reopen after the
//! runner restarts. No provider, network or external process is used.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use apollo_client::connect::ApiClient;
use apollo_core::execution::{
    AdapterKind, MeasurementStatus, ResolvedIdentity, UsageAmounts, UsageObservation,
};
use apollo_core::sources::sha256_hex;
use apollo_core::wire::{RegisterProject, RegisterSource};
use apollo_core::workflows::{
    ClaimJudgement, DraftCitation, Finding, ReviewVerdict, StepName, Support, Verdict, WriterDraft,
};
use apollo_desktop::Bridge;
use apollo_service::bootstrap::{start_service_with_metrics, ListenerMetrics};
use apollo_service::execution::{AdapterRegistry, DispatchError, ExecutionRuntime, FakeAdapter};
use apollo_service::executor::ExecutorConfig;
use apollo_service::reviewed_report::{
    ReportStepAdapter, ReportStepRegistry, StepOutput, StepRequest,
};
use apollo_service::store::exec::ProfileInput;
use base64::Engine as _;
use serde_json::{json, Value};
use tokio::runtime::Runtime;

use crate::page::{attach, bridge_context, with_bridge, Page, Scenario};

pub const ALL: &[Scenario] = &[(
    "wf12_report_request_links_the_exact_revision_after_restart",
    report_request,
)];

const WRITER: AdapterKind = AdapterKind::CliCodex;
const REVIEWER: AdapterKind = AdapterKind::CliClaude;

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
            StepName::Review => serde_json::to_vec(&ReviewVerdict {
                draft_sha256: sha256_hex(request.draft.unwrap()),
                verdict: Verdict::Approve,
                claims: vec![ClaimJudgement {
                    claim_id: "c1".into(),
                    support: Support::Supported,
                    note: String::new(),
                }],
            }),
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

fn metrics() -> ListenerMetrics {
    let mut adapters = AdapterRegistry::default();
    adapters.register(FakeAdapter::new(WRITER));
    adapters.register(FakeAdapter::new(REVIEWER));
    let mut report_steps = ReportStepRegistry::default();
    report_steps.register(Arc::new(Step(WRITER)));
    report_steps.register(Arc::new(Step(REVIEWER)));
    ListenerMetrics {
        executor_config: ExecutorConfig {
            execution: ExecutionRuntime {
                adapters,
                barriers: None,
            },
            report_steps,
            ..ExecutorConfig::default()
        },
        ..Default::default()
    }
}

fn notes(dir: &Path) -> PathBuf {
    let scope = dir.join("notes");
    std::fs::create_dir(&scope).unwrap();
    std::fs::write(scope.join("old.md"), "# Policy v1\n\nRetention: 30 days\n").unwrap();
    std::fs::write(scope.join("new.md"), "# Policy v2\n\nRetention: 90 days\n").unwrap();
    scope
}

async fn register(client: &ApiClient, scope: &Path) {
    let project = RegisterProject {
        project_id: "policies".into(),
        scope_root: scope.to_str().unwrap().into(),
        grant_read: true,
    };
    client.register_project("test:p", &project).await.unwrap();
    for name in ["old", "new"] {
        let source = RegisterSource {
            source_id: name.into(),
            path: scope.join(format!("{name}.md")).to_str().unwrap().into(),
            grant_read: true,
        };
        let key = format!("test:{name}");
        client
            .register_source("policies", &key, &source)
            .await
            .unwrap();
    }
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < deadline, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn request(goal: &str) -> Value {
    json!({ "kind": "submit_report", "payload": {
        "project_id": "policies",
        "goal": goal,
        "source_ids": ["old", "new"],
        "workflow": {
            "writer": { "profile_id": "writer" },
            "reviewer": { "profile_id": "reviewer" },
            "report": { "path": "retention.md" },
            "spend": { "max_cost_micros_usd": null, "max_total_tokens": null, "max_requests": 2 },
        },
    } })
}

/// The exact result as the page reads it: snapshot, report bytes, evidence bytes and receipts.
fn result(page: &Page, run_id: &Value) -> Value {
    let snapshot = page.data("run_get", json!({ "run_id": run_id }));
    let report = &snapshot["outcome"]["report"];
    let content = page.data(
        "artifact_get",
        json!({ "run_id": run_id, "ref_id": report["ref_id"] }),
    );
    let evidence: Vec<Value> = snapshot["outcome"]["evidence"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            page.data(
                "evidence_get",
                json!({ "run_id": run_id, "ref_id": e["ref_id"] }),
            )
        })
        .collect();
    let steps: Vec<Value> = ["write", "review"]
        .iter()
        .map(|step| page.data("run_step_get", json!({ "run_id": run_id, "step": step })))
        .collect();
    json!({ "snapshot": snapshot, "report": content, "evidence": evidence, "steps": steps })
}

fn report_request(dir: &Path) {
    let scope = notes(dir);
    let root = dir.join("data");
    let runtime = Arc::new(Runtime::new().unwrap());
    let service = runtime
        .block_on(start_service_with_metrics(&root, metrics()))
        .unwrap();
    crate::common::choose_default_workspace(&service);
    let generation = runtime.block_on(async {
        let generation = attach(&root).await;
        register(&generation.client, &scope).await;
        for (profile, kind) in [("writer", WRITER), ("reviewer", REVIEWER)] {
            service
                .store
                .exec_put_profile(&ProfileInput::new(profile, kind))
                .unwrap();
            service
                .store
                .exec_set_destination_approval("policies", kind.canonical_destination(), true, None)
                .unwrap();
            generation.client.probe_profile(profile).await.unwrap();
        }
        generation
    });
    let service = Arc::new(Mutex::new(Some(service)));
    let held = service.clone();
    let rt = runtime.clone();
    let restart_root = root.clone();
    with_bridge(
        &root,
        bridge_context(),
        Bridge::new(generation),
        move |page| {
            let attached = page.ok("attach_get", json!({}));
            assert_eq!(attached["features"]["reviewed_report"], true, "{attached}");

            // A selection the Core rules refuse never becomes an intent.
            let mut same = request("Same profile");
            same["payload"]["workflow"]["reviewer"]["profile_id"] = json!("writer");
            assert_eq!(page.error("intent_create", same)["code"], "invalid_request");

            let view = page.ok("intent_create", request("Summarize the retention change"));
            assert_eq!(view["summary"]["report_path"], "retention.md");
            let sent = page.ok("intent_send", json!({ "intent_id": view["intent_id"] }));
            assert_eq!(sent["state"], "settled", "{sent}");
            let run_id = sent["data"]["run_id"].clone();
            until("the report run settles", || {
                page.data("run_get", json!({ "run_id": run_id }))["state"] == "succeeded"
            });

            // The result link names one exact r1, and its bytes and evidence read back.
            let before = result(&page, &run_id);
            let published = &before["snapshot"]["workflow"]["published"];
            assert_eq!(published["revision"], 1);
            assert_eq!(before["report"]["sha256"], published["sha256"]);
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(before["report"]["bytes"].as_str().unwrap())
                .unwrap();
            assert_eq!(sha256_hex(&bytes), published["sha256"].as_str().unwrap());
            assert!(String::from_utf8(bytes)
                .unwrap()
                .contains("Retention grew to 90 days"));
            assert_eq!(before["evidence"].as_array().unwrap().len(), 3);
            assert_eq!(
                before["steps"][1]["profile_id"], "reviewer",
                "{}",
                before["steps"][1]
            );
            assert!(before["snapshot"]["execution"].is_null());

            // The runner restarts; the same result reopens after the bridge attaches again.
            let old = held.lock().unwrap().take().unwrap();
            rt.block_on(old.shutdown()).unwrap();
            let again = rt
                .block_on(start_service_with_metrics(&restart_root, metrics()))
                .unwrap();
            *held.lock().unwrap() = Some(again);
            until("the bridge attaches again", || {
                page.ok("attach_retry", json!({}))["state"] == "attached"
            });
            let after = result(&page, &run_id);
            assert_eq!(after, before);
        },
    );
    let last = service.lock().unwrap().take();
    if let Some(service) = last {
        runtime.block_on(service.shutdown()).unwrap();
    }
}
