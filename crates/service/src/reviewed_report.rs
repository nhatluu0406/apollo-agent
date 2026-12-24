//! Reviewed report execution (workflows contract, WF1.1): the step adapter boundary and the
//! service-owned pipeline that pins sources, runs the Writer step, checks the rendered draft
//! without the adapter, runs the Reviewer step and publishes the exact checked bytes as r1.
//!
//! Each step dispatches at most once, only after its durable `may_dispatch` marker commits.
//! The Files revision and the run's success receipt commit in one profile transaction, so a
//! Stop, revocation or restart that wins the cutoff leaves no revision.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use apollo_core::execution::{AdapterKind, ResolvedIdentity, UsageObservation};
use apollo_core::runs::EventKind;
use apollo_core::sources::{sha256_hex, PinnedSource, SourceResolutionError};
use apollo_core::wire::{Check, RunState};
use apollo_core::workflows::{
    check_draft, check_review, render_report, review_step_input, write_step_input, ReviewVerdict,
    StepName, StepState, WriterDraft, MAX_PINNED_TOTAL_BYTES,
};
use tokio::sync::watch;
use uuid::Uuid;

use crate::execution::DispatchError;
use crate::executor::ExecutorConfig;
use crate::sources::{read_retained_blob, resolve_and_pin_source};
pub use crate::store::exec::workflow::StepBinding;
use crate::store::exec::workflow::{StepDenial, StepFinish, WfContext, WfPublication};
use crate::store::{PinnedEvidenceRecord, RunExecutionContext, StateStore};

/// One step's request. The step receives its inputs as data and gains no grant, tool or path.
pub struct StepRequest<'a> {
    pub run_id: Uuid,
    pub step: StepName,
    pub profile_id: &'a str,
    pub profile_revision: i64,
    pub goal: &'a str,
    pub report_path: &'a str,
    pub sources: &'a [PinnedSource],
    /// The exact rendered draft, for the review step.
    pub draft: Option<&'a [u8]>,
    /// The canonical step input whose digest is the step's `input_sha256`.
    pub input: &'a [u8],
    pub timeout: Duration,
    /// The pinned profile revision, readiness digest and adapter version, read when the step's
    /// marker committed. A CLI adapter passes them to its dispatch gate (workflows 6.1a).
    pub binding: &'a StepBinding,
    /// Fresh per-run directory `tmp/exec-{run_id}`, created only after the marker committed
    /// and removed when the step returns.
    pub work_dir: &'a Path,
}

/// The parts of a step request known before its marker commits.
struct StepPlan<'a> {
    goal: &'a str,
    report_path: &'a str,
    sources: &'a [PinnedSource],
    draft: Option<&'a [u8]>,
    input: &'a [u8],
}

/// A step's raw structured output: a `WriterDraft` or `ReviewVerdict` JSON object.
#[derive(Debug, Clone)]
pub struct StepOutput {
    pub body: Vec<u8>,
    pub resolved: ResolvedIdentity,
    pub usage: UsageObservation,
    pub provider_request_id: Option<String>,
}

/// The adapter boundary for reviewed report steps. The production `cli:codex` adapter and test
/// fixtures implement it; the runner advertises `features.reviewed_report` only when one is
/// registered.
pub trait ReportStepAdapter: Send + Sync {
    fn adapter_kind(&self) -> AdapterKind;
    /// Runs one step. Called at most once per `(run_id, step)`, only after its marker commits.
    /// Must poll `cancel` and stop promptly when it returns `true`.
    #[allow(clippy::result_large_err)]
    fn run_step(
        &self,
        request: &StepRequest<'_>,
        cancel: &dyn Fn() -> bool,
    ) -> Result<StepOutput, DispatchError>;
}

#[derive(Clone, Default)]
pub struct ReportStepRegistry {
    adapters: Vec<Arc<dyn ReportStepAdapter>>,
}

impl ReportStepRegistry {
    pub fn register(&mut self, adapter: Arc<dyn ReportStepAdapter>) {
        self.adapters
            .retain(|existing| existing.adapter_kind() != adapter.adapter_kind());
        self.adapters.push(adapter);
    }

    pub fn get(&self, kind: AdapterKind) -> Option<Arc<dyn ReportStepAdapter>> {
        self.adapters
            .iter()
            .find(|a| a.adapter_kind() == kind)
            .cloned()
    }

    pub fn is_empty(&self) -> bool {
        self.adapters.is_empty()
    }
}

fn settle(store: &StateStore, run_id: Uuid, state: RunState, reason: &str, checks: Vec<Check>) {
    let _ = store.settle_run_terminal(run_id, state, reason, checks);
}

fn settle_denial(store: &StateStore, run_id: Uuid, denial: StepDenial, checks: Vec<Check>) {
    let (state, reason) = denial.terminal();
    settle(store, run_id, state, reason, checks);
}

/// The current authority loss of a run, as the same denial the dispatch check would return.
fn authority_loss(store: &StateStore, run_id: Uuid) -> Option<StepDenial> {
    store.wf_authority_loss(run_id)
}

fn load_pin(data_root: &Path, rec: &PinnedEvidenceRecord) -> Option<PinnedSource> {
    let bytes = read_retained_blob(data_root, &rec.storage_rel_path).ok()?;
    if sha256_hex(&bytes) != rec.sha256 {
        return None;
    }
    Some(PinnedSource {
        ref_id: rec.ref_id,
        source_id: rec.source_id.clone().unwrap_or_default(),
        source_order: rec.source_order.unwrap_or(0),
        sha256: rec.sha256.clone(),
        media_type: apollo_core::sources::MEDIA_TYPE_MARKDOWN.to_string(),
        bytes,
        file_identity: rec.file_identity,
    })
}

/// Pins every submitted source in order. `Err` carries the settled state and reason.
fn pin_sources(
    store: &StateStore,
    data_root: &Path,
    run_id: Uuid,
    ctx: &RunExecutionContext,
) -> Result<Vec<PinnedSource>, (RunState, &'static str)> {
    let mut pins = Vec::with_capacity(ctx.submitted_source_ids.len());
    for (order, source_id) in ctx.submitted_source_ids.iter().enumerate() {
        let existing = ctx
            .pinned_evidence
            .iter()
            .find(|r| r.kind == "source_snapshot" && r.source_order == Some(order as i64));
        let pin = match existing {
            Some(rec) => load_pin(data_root, rec).ok_or((RunState::Failed, "input_unavailable"))?,
            None => match resolve_and_pin_source(
                store,
                data_root,
                run_id,
                &ctx.project_id,
                source_id,
                order as i64,
            ) {
                Ok(resolved) => resolved.pinned,
                Err(SourceResolutionError::RunNotActive(_)) => {
                    return Err((RunState::Cancelled, "stop_requested"))
                }
                Err(err) => return Err((RunState::Failed, err.outcome_reason())),
            },
        };
        pins.push(pin);
    }
    let total: usize = pins.iter().map(|p| p.bytes.len()).sum();
    if pins.is_empty() || total > MAX_PINNED_TOTAL_BYTES {
        return Err((RunState::Failed, "input_unavailable"));
    }
    Ok(pins)
}

enum StepResult {
    Output(Box<StepOutput>),
    /// The run was settled (or the service is shutting down).
    Settled,
}

/// Dispatches one step through its durable marker. Settles the run on any refusal or failure.
#[allow(clippy::too_many_arguments)]
fn dispatch_step(
    store: &StateStore,
    data_root: &Path,
    run_id: Uuid,
    wf: &WfContext,
    step: StepName,
    plan: StepPlan<'_>,
    config: &ExecutorConfig,
    shutdown_rx: &watch::Receiver<bool>,
    checks: &[Check],
) -> StepResult {
    let row = match step {
        StepName::Write => &wf.write,
        StepName::Review => &wf.review,
    };
    let input_sha = sha256_hex(plan.input);
    let binding = match store.wf_begin_step(run_id, step, &input_sha) {
        Ok(Ok(binding)) => binding,
        Ok(Err(denial)) => {
            settle_denial(store, run_id, denial, checks.to_vec());
            return StepResult::Settled;
        }
        Err(_) => return StepResult::Settled,
    };
    let finish = |state: StepState,
                  output: Option<&str>,
                  usage: Option<&UsageObservation>,
                  resolved: Option<&ResolvedIdentity>,
                  request_id: Option<&str>,
                  unresolved: bool| {
        let _ = store.wf_finish_step(
            run_id,
            step,
            &StepFinish {
                state,
                output_sha256: output,
                usage,
                resolved,
                provider_request_id: request_id,
                effect_unresolved: unresolved,
            },
        );
    };
    let Some(adapter) = config.report_steps.get(row.adapter_kind) else {
        finish(StepState::Failed, None, None, None, None, false);
        settle(
            store,
            run_id,
            RunState::Failed,
            "capability_unavailable",
            checks.to_vec(),
        );
        return StepResult::Settled;
    };
    if *shutdown_rx.borrow() || store.is_closed() {
        return StepResult::Settled;
    }
    let work_dir = data_root.join("tmp").join(format!("exec-{run_id}"));
    let _ = std::fs::remove_dir_all(&work_dir);
    if std::fs::create_dir_all(&work_dir).is_err() {
        finish(StepState::Failed, None, None, None, None, false);
        settle(
            store,
            run_id,
            RunState::Failed,
            "internal_error",
            checks.to_vec(),
        );
        return StepResult::Settled;
    }
    let request = StepRequest {
        run_id,
        step,
        profile_id: &row.profile_id,
        profile_revision: row.profile_revision,
        goal: plan.goal,
        report_path: plan.report_path,
        sources: plan.sources,
        draft: plan.draft,
        input: plan.input,
        timeout: step_timeout(store, &row.profile_id, row.profile_revision),
        binding: &binding,
        work_dir: &work_dir,
    };
    let cancel =
        || *shutdown_rx.borrow() || store.is_closed() || authority_loss(store, run_id).is_some();
    let result = adapter.run_step(&request, &cancel);
    let _ = std::fs::remove_dir_all(&work_dir);
    if store.is_closed() || *shutdown_rx.borrow() {
        // Restart recovery classifies the dispatched step.
        return StepResult::Settled;
    }
    match result {
        Ok(output) => {
            if let Some(denial) = authority_loss(store, run_id) {
                // Late output after a Stop or revocation is discarded; only usage is kept.
                finish(
                    if denial == StepDenial::Stop {
                        StepState::Cancelled
                    } else {
                        StepState::Failed
                    },
                    None,
                    Some(&output.usage),
                    Some(&output.resolved),
                    output.provider_request_id.as_deref(),
                    false,
                );
                settle_denial(store, run_id, denial, checks.to_vec());
                return StepResult::Settled;
            }
            StepResult::Output(Box::new(output))
        }
        Err(DispatchError::Cancelled { usage }) => {
            let denial = authority_loss(store, run_id).unwrap_or(StepDenial::Stop);
            finish(
                StepState::Cancelled,
                None,
                usage.as_ref(),
                None,
                None,
                false,
            );
            settle_denial(store, run_id, denial, checks.to_vec());
            StepResult::Settled
        }
        Err(DispatchError::Failed {
            reason,
            usage,
            resolved,
        }) => {
            finish(
                StepState::Failed,
                None,
                usage.as_ref(),
                resolved.as_ref(),
                None,
                false,
            );
            match authority_loss(store, run_id) {
                Some(denial) => settle_denial(store, run_id, denial, checks.to_vec()),
                None => settle(store, run_id, RunState::Failed, reason, checks.to_vec()),
            }
            StepResult::Settled
        }
        Err(DispatchError::Refused { reason }) => {
            finish(StepState::Failed, None, None, None, None, false);
            settle(store, run_id, RunState::Failed, reason, checks.to_vec());
            StepResult::Settled
        }
        Err(DispatchError::EffectUnresolved {
            reason,
            usage,
            resolved,
        }) => {
            finish(
                StepState::Failed,
                None,
                usage.as_ref(),
                resolved.as_ref(),
                None,
                true,
            );
            // As for a single attempt: `interrupted` with `reconciliation_required`, and the
            // step keeps its slot until the effect is proven absent.
            let _ = reason;
            let _ = store.exec_settle_effect_unresolved(run_id);
            StepResult::Settled
        }
    }
}

fn step_timeout(store: &StateStore, profile_id: &str, revision: i64) -> Duration {
    let ms = store
        .exec_get_profile(profile_id, Some(revision))
        .ok()
        .flatten()
        .map(|p| p.bounds.timeout_ms)
        .unwrap_or(120_000);
    Duration::from_millis(ms.max(1) as u64)
}

/// Retains the review verdict as `check_input` evidence. Returns its ref and digest.
fn retain_verdict(
    store: &StateStore,
    data_root: &Path,
    run_id: Uuid,
    body: &[u8],
) -> Option<(Uuid, String)> {
    let ref_id = Uuid::new_v4();
    let rel = format!("evidence/{run_id}/{ref_id}.json");
    let full = data_root
        .join("evidence")
        .join(run_id.to_string())
        .join(format!("{ref_id}.json"));
    crate::sources::write_immutable_evidence_file(&full, body).ok()?;
    let sha = sha256_hex(body);
    store
        .wf_record_verdict_evidence(run_id, ref_id, &sha, body.len() as i64, &rel)
        .ok()?;
    Some((ref_id, sha))
}

/// Drives one reviewed report run to a terminal state. `ctx` is the run's execution context
/// after it entered `running`.
pub(crate) fn execute(
    store: &StateStore,
    data_root: &Path,
    run_id: Uuid,
    ctx: &RunExecutionContext,
    wf: WfContext,
    config: &ExecutorConfig,
    shutdown_rx: &watch::Receiver<bool>,
) {
    if wf.write.state != StepState::Pending || wf.write.dispatched {
        // A dispatched step is never redispatched; restart recovery owns it.
        return;
    }
    let sources = match pin_sources(store, data_root, run_id, ctx) {
        Ok(sources) => sources,
        Err((state, reason)) => {
            settle(store, run_id, state, reason, Vec::new());
            return;
        }
    };
    if let Some(hooks) = &config.hooks {
        hooks.before_compare(run_id);
    }
    let goal = ctx.goal.as_str();
    let report_path = wf.selection.report.path.as_str();

    // Writer step.
    let write_input = write_step_input(goal, report_path, &sources);
    let output = match dispatch_step(
        store,
        data_root,
        run_id,
        &wf,
        StepName::Write,
        StepPlan {
            goal,
            report_path,
            sources: &sources,
            draft: None,
            input: &write_input,
        },
        config,
        shutdown_rx,
        &[],
    ) {
        StepResult::Output(output) => *output,
        StepResult::Settled => return,
    };
    let draft: WriterDraft = match apollo_core::admission::parse_strict_request_within(
        &output.body,
        4 * 1024 * 1024,
        "writer draft",
    ) {
        Ok(draft) => draft,
        Err(_) => {
            let _ = store.wf_finish_step(
                run_id,
                StepName::Write,
                &StepFinish {
                    state: StepState::Failed,
                    output_sha256: Some(&sha256_hex(&output.body)),
                    usage: Some(&output.usage),
                    resolved: Some(&output.resolved),
                    provider_request_id: output.provider_request_id.as_deref(),
                    effect_unresolved: false,
                },
            );
            settle(
                store,
                run_id,
                RunState::Failed,
                "output_invalid",
                Vec::new(),
            );
            return;
        }
    };
    // Core renders the draft; a draft it refuses to render keeps the raw output as the
    // step output and fails `report_structure_valid`.
    let rendered = render_report(goal, &sources, &draft).unwrap_or_else(|_| output.body.clone());
    let rendered_sha = sha256_hex(&rendered);
    let _ = store.wf_finish_step(
        run_id,
        StepName::Write,
        &StepFinish {
            state: StepState::Succeeded,
            output_sha256: Some(&rendered_sha),
            usage: Some(&output.usage),
            resolved: Some(&output.resolved),
            provider_request_id: output.provider_request_id.as_deref(),
            effect_unresolved: false,
        },
    );
    let _ = store.wf_record_draft(run_id, &draft, &rendered);

    // Independent checks on the rendered bytes, without the adapter.
    let draft_checks = check_draft(goal, &sources, &draft, &rendered, &rendered_sha);
    let mut checks = draft_checks.checks.clone();
    let _ = store.wf_record_checks(run_id, &checks, None);
    if let Some(reason) = draft_checks.failure {
        settle(store, run_id, RunState::Failed, reason, checks);
        return;
    }

    // Reviewer step: the same pinned bytes plus the exact draft, as data.
    let wf = match store.wf_context(run_id) {
        Ok(Some(wf)) => wf,
        _ => return,
    };
    let review_input = review_step_input(goal, &sources, &rendered);
    let output = match dispatch_step(
        store,
        data_root,
        run_id,
        &wf,
        StepName::Review,
        StepPlan {
            goal,
            report_path,
            sources: &sources,
            draft: Some(&rendered),
            input: &review_input,
        },
        config,
        shutdown_rx,
        &checks,
    ) {
        StepResult::Output(output) => *output,
        StepResult::Settled => return,
    };
    let verdict_sha = sha256_hex(&output.body);
    let parsed: Result<ReviewVerdict, _> = apollo_core::admission::parse_strict_request_within(
        &output.body,
        1024 * 1024,
        "review verdict",
    );
    let _ = store.wf_finish_step(
        run_id,
        StepName::Review,
        &StepFinish {
            state: if parsed.is_ok() {
                StepState::Succeeded
            } else {
                StepState::Failed
            },
            output_sha256: Some(&verdict_sha),
            usage: Some(&output.usage),
            resolved: Some(&output.resolved),
            provider_request_id: output.provider_request_id.as_deref(),
            effect_unresolved: false,
        },
    );
    let verdict = match parsed {
        Ok(verdict) => verdict,
        Err(_) => {
            settle(store, run_id, RunState::Failed, "output_invalid", checks);
            return;
        }
    };
    let Some((verdict_ref, verdict_digest)) =
        retain_verdict(store, data_root, run_id, &output.body)
    else {
        settle(store, run_id, RunState::Failed, "internal_error", checks);
        return;
    };
    let review_checks = check_review(
        &draft,
        &rendered_sha,
        &verdict,
        Some(apollo_core::wire::EvidenceRef {
            ref_id: verdict_ref,
            sha256: Some(verdict_digest),
            kind: Some("check_input".into()),
        }),
    );
    checks.extend(review_checks.checks.clone());
    let _ = store.wf_record_checks(run_id, &checks, Some((&verdict, verdict_ref)));
    if let Some(reason) = review_checks.failure {
        settle(store, run_id, RunState::Failed, reason, checks);
        return;
    }

    // Publication.
    if store
        .transition_run(
            run_id,
            RunState::Verifying,
            EventKind::StateChanged,
            None,
            None,
        )
        .is_err()
    {
        if let Some(denial) = authority_loss(store, run_id) {
            settle_denial(store, run_id, denial, checks);
        }
        return;
    }
    if let Some(hooks) = &config.hooks {
        hooks.before_final_receipt(run_id);
    }
    let Some(workspaces) = config.workspaces.as_ref() else {
        settle(
            store,
            run_id,
            RunState::Failed,
            "workspace_unavailable",
            checks,
        );
        return;
    };
    // Retain the exact rendered bytes before the publication transaction names them.
    let artifact_rel_path = format!("artifacts/{run_id}/report.md");
    let artifact_full = data_root
        .join("artifacts")
        .join(run_id.to_string())
        .join("report.md");
    if crate::sources::write_immutable_evidence_file(&artifact_full, &rendered).is_err() {
        settle(store, run_id, RunState::Failed, "internal_error", checks);
        return;
    }
    let artifact_len = rendered.len() as i64;
    let profile_str = store.profile_id().to_string();
    let project_id = wf.project_id.clone();
    let now = store
        .clock_now()
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let checks_for_tx = checks.clone();
    let published = workspaces.publish_reviewed_report(
        run_id,
        wf.collection_id,
        report_path,
        wf.selection.report.slug.as_deref(),
        &rendered,
        |tx, revision| {
            let (evidence, derived_from, run_evidence) =
                crate::store::exec::workflow::publication_evidence_in_tx(tx, run_id, &project_id)
                    .map_err(|e| crate::workspace::WsError::Internal(e.to_string()))?;
            let result = crate::store::exec::workflow::commit_publication_in_tx(
                tx,
                &profile_str,
                &WfPublication {
                    run_id,
                    revision: revision.clone(),
                    evidence: &evidence,
                    derived_from,
                    checks: checks_for_tx,
                    run_evidence,
                    now,
                    artifact_rel_path,
                    artifact_len,
                },
            )
            .map_err(|e| crate::workspace::WsError::Internal(e.to_string()))?;
            Ok(result
                .map(|_| evidence)
                .map_err(|denial| denial.terminal().1))
        },
    );
    match published {
        Ok(Ok(_)) => {
            store.event_notify().notify_waiters();
            if let Some(hooks) = &config.hooks {
                hooks.after_final_receipt(run_id);
            }
        }
        Ok(Err(reason)) => {
            let state = if reason == "stop_requested" {
                RunState::Cancelled
            } else {
                RunState::Failed
            };
            settle(store, run_id, state, reason, checks);
        }
        Err(_) => {
            settle(store, run_id, RunState::Failed, "internal_error", checks);
        }
    }
}
