use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use apollo_core::comparison::{compare_pinned_sources, verify_staged_comparison, StagedComparison};
use apollo_core::runs::EventKind;
use apollo_core::sources::{
    sha256_hex, PinnedSource, SourceResolutionError, WindowsFileIdentity, MEDIA_TYPE_MARKDOWN,
};
use apollo_core::wire::RunState;
use chrono::Duration as ChronoDuration;
use tokio::sync::{watch, Notify};
use uuid::Uuid;

use crate::execution::{
    DispatchError, DispatchGateRequest, DispatchPoint, DispatchRequest, ExecutionRuntime,
};
use crate::provider::{OpenAiResponsesAdapter, ProviderError};
use crate::sources::{read_retained_blob, resolve_and_pin_source};
use crate::store::exec::{AuthorityLoss, DispatchDecision, ExecDispatchInfo};
use crate::store::{PinnedEvidenceRecord, StateStore};

/// Default TTL for a missing-source decision prompt.
pub const DEFAULT_DECISION_TTL_SECS: i64 = 1800;

/// Optional internal execution hooks for deterministic integration tests (C3.2/C3.3/C4.1).
/// Never exposed over HTTP or CLI.
pub trait ExecutionHooks: Send + Sync {
    /// Optional hook invoked while the run is `running`, with its inputs pinned and before any
    /// comparison or provider dispatch.
    fn before_compare(&self, _run_id: Uuid) {}
    /// Optional hook to mutate staged comparison output before independent verification.
    fn before_verify(&self, _run_id: Uuid, _staged: &mut StagedComparison) {}
    /// Optional hook invoked after independent verification passes, right before recording publication intent.
    fn before_intent(&self, _run_id: Uuid) {}
    /// Optional hook invoked after publication intent is recorded, right before no-replace move.
    fn before_publish(&self, _run_id: Uuid, _target_path: &Path) {}
    /// Optional hook invoked immediately after no-replace move succeeds, before recording ownership in SQLite.
    fn after_publish_before_ownership(&self, _run_id: Uuid, _target_path: &Path) {}
    /// Optional hook invoked after owned publication is recorded, right before final receipt cutoff.
    fn before_final_receipt(&self, _run_id: Uuid) {}
    /// Optional hook invoked immediately after final receipt commits.
    fn after_final_receipt(&self, _run_id: Uuid) {}
}

#[derive(Clone)]
pub struct ExecutorConfig {
    pub decision_ttl: ChronoDuration,
    pub hooks: Option<Arc<dyn ExecutionHooks>>,
    /// Optional service-owned structured-output provider adapter (C5.2).
    /// `None` preserves the deterministic Core comparison workflow as the default.
    pub provider: Option<OpenAiResponsesAdapter>,
    /// Profile-selected execution adapters and fixture barriers (C6.2). Empty by default.
    pub execution: ExecutionRuntime,
    pub diagnostics: Option<apollo_client::diagnostics::DiagnosticsProducer>,
    /// Reviewed report step adapters (WF1.1). The service adds the production `cli:codex`
    /// step adapter at start-up (WF1.2a); the runner advertises `features.reviewed_report`
    /// when any is registered.
    pub report_steps: crate::reviewed_report::ReportStepRegistry,
    /// The Files store that publishes reviewed reports. Set by the service at start-up.
    pub workspaces: Option<Arc<crate::workspace::Workspaces>>,
}

impl Default for ExecutorConfig {
    fn default() -> Self {
        Self {
            decision_ttl: ChronoDuration::seconds(DEFAULT_DECISION_TTL_SECS),
            hooks: None,
            provider: None,
            execution: ExecutionRuntime::default(),
            diagnostics: None,
            report_steps: Default::default(),
            workspaces: None,
        }
    }
}

/// Spawns the service-owned background execution worker that drives committed
/// `submit`, `retry`, and resumed `decision` runs outside HTTP handlers.
pub fn spawn_executor(
    store: StateStore,
    data_root: PathBuf,
    work_notify: Arc<Notify>,
    mut shutdown_rx: watch::Receiver<bool>,
    config: ExecutorConfig,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            if *shutdown_rx.borrow() || store.is_closed() {
                break;
            }

            let store_clone = store.clone();
            let root_clone = data_root.clone();
            let cfg_clone = config.clone();
            let notify_clone = Arc::clone(&work_notify);
            let shutdown_clone = shutdown_rx.clone();
            let _ = tokio::task::spawn_blocking(move || {
                process_pending_work(
                    &store_clone,
                    &root_clone,
                    &cfg_clone,
                    &notify_clone,
                    &shutdown_clone,
                );
            })
            .await;

            if *shutdown_rx.borrow() || store.is_closed() {
                break;
            }

            let notified = work_notify.notified();
            tokio::pin!(notified);
            tokio::select! {
                biased;
                _ = wait_shutdown(&mut shutdown_rx) => break,
                _ = &mut notified => {}
                _ = tokio::time::sleep(Duration::from_millis(250)) => {}
            }
        }
    })
}

async fn wait_shutdown(rx: &mut watch::Receiver<bool>) {
    if *rx.borrow_and_update() {
        return;
    }
    while rx.changed().await.is_ok() {
        if *rx.borrow() {
            return;
        }
    }
}

fn process_pending_work(
    store: &StateStore,
    data_root: &Path,
    config: &ExecutorConfig,
    work_notify: &Arc<Notify>,
    shutdown_rx: &watch::Receiver<bool>,
) {
    if store.is_closed() {
        return;
    }
    let _ = store.expire_open_decisions();

    let runnable = match store.list_executable_runs() {
        Ok(ids) => ids,
        Err(_) => return,
    };

    for run_id in runnable {
        if store.is_closed() || *shutdown_rx.borrow() {
            break;
        }
        execute_one_run(store, data_root, run_id, config, work_notify, shutdown_rx);
    }
}

fn execute_one_run(
    store: &StateStore,
    data_root: &Path,
    run_id: Uuid,
    config: &ExecutorConfig,
    work_notify: &Arc<Notify>,
    shutdown_rx: &watch::Receiver<bool>,
) {
    let ctx = match store.load_run_execution_context(run_id) {
        Ok(c) => c,
        Err(_) => return,
    };

    if ctx.state.is_terminal() {
        return;
    }
    if ctx.cancel_requested {
        let _ =
            store.settle_run_terminal(run_id, RunState::Cancelled, "stop_requested", Vec::new());
        return;
    }

    // 1. Transition queued -> running if needed.
    if ctx.state == RunState::Queued {
        match store.transition_run(
            run_id,
            RunState::Running,
            EventKind::StateChanged,
            None,
            None,
        ) {
            Ok(_) => {}
            Err(_) => return,
        }
    }

    // Reviewed report runs follow their own two-step pipeline (workflows contract).
    match store.wf_context(run_id) {
        Ok(Some(wf)) => {
            crate::reviewed_report::execute(
                store,
                data_root,
                run_id,
                &ctx,
                wf,
                config,
                shutdown_rx,
            );
            return;
        }
        Ok(None) => {}
        Err(_) => return,
    }

    // 2. Ensure first source (order 0) is pinned — retaining any already-pinned revision
    //    (e.g., when resuming from waiting_for_input or after restart).
    let Some(first_source_id) = ctx.submitted_source_ids.first() else {
        let _ =
            store.settle_run_terminal(run_id, RunState::Failed, "input_unavailable", Vec::new());
        return;
    };

    let pin0 = match find_pinned_by_order(&ctx.pinned_evidence, 0) {
        Some(existing) => match load_pinned_source_from_record(data_root, existing) {
            Ok(pin) => pin,
            Err(_) => {
                let _ = store.settle_run_terminal(
                    run_id,
                    RunState::Failed,
                    "input_unavailable",
                    Vec::new(),
                );
                return;
            }
        },
        None => match resolve_and_pin_source(
            store,
            data_root,
            run_id,
            &ctx.project_id,
            first_source_id,
            0,
        ) {
            Ok(resolved) => resolved.pinned,
            Err(SourceResolutionError::RunNotActive(_)) => {
                let _ = store.settle_run_terminal(
                    run_id,
                    RunState::Cancelled,
                    "stop_requested",
                    Vec::new(),
                );
                return;
            }
            Err(err) => {
                let _ = store.settle_run_terminal(
                    run_id,
                    RunState::Failed,
                    err.outcome_reason(),
                    Vec::new(),
                );
                return;
            }
        },
    };

    // 3. Determine second source (either submitted[1] or decision-selected option).
    let second_source_id = if let Some(second) = ctx.submitted_source_ids.get(1) {
        second.clone()
    } else if let Some(selected) = ctx.selected_option_id.clone() {
        selected
    } else {
        // One source submitted and no decision yet: offer one selection from currently eligible IDs.
        let options = match store.list_eligible_decision_options(&ctx.project_id, first_source_id) {
            Ok(opts) => opts,
            Err(_) => {
                let _ = store.settle_run_terminal(
                    run_id,
                    RunState::Failed,
                    "internal_error",
                    Vec::new(),
                );
                return;
            }
        };
        if options.is_empty() {
            let _ = store.settle_run_terminal(
                run_id,
                RunState::Failed,
                "input_unavailable",
                Vec::new(),
            );
            return;
        }
        let _ = store.open_source_decision(run_id, options, config.decision_ttl);
        return;
    };

    // 4. Pin second source (order 1).
    let pin1 = match find_pinned_by_order(&ctx.pinned_evidence, 1) {
        Some(existing) => match load_pinned_source_from_record(data_root, existing) {
            Ok(pin) => pin,
            Err(_) => {
                let _ = store.settle_run_terminal(
                    run_id,
                    RunState::Failed,
                    "input_unavailable",
                    Vec::new(),
                );
                return;
            }
        },
        None => match resolve_and_pin_source(
            store,
            data_root,
            run_id,
            &ctx.project_id,
            &second_source_id,
            1,
        ) {
            Ok(resolved) => resolved.pinned,
            Err(SourceResolutionError::RunNotActive(_)) => {
                let _ = store.settle_run_terminal(
                    run_id,
                    RunState::Cancelled,
                    "stop_requested",
                    Vec::new(),
                );
                return;
            }
            Err(err) => {
                let _ = store.settle_run_terminal(
                    run_id,
                    RunState::Failed,
                    err.outcome_reason(),
                    Vec::new(),
                );
                return;
            }
        },
    };

    if let Some(hooks) = &config.hooks {
        hooks.before_compare(run_id);
    }

    // 5. Run comparison adapter (outside SQLite write lock).
    //    Deterministic Core comparison remains the default when `config.provider` is `None`.
    let mut selected_adapter = None;
    let selected_staged = match store.exec_dispatch_info(run_id) {
        Err(_) => return,
        Ok(None) => None,
        Ok(Some(info)) => {
            match dispatch_selected(
                store,
                data_root,
                run_id,
                &ctx.goal,
                [&pin0, &pin1],
                info,
                config,
                shutdown_rx,
            ) {
                Some((staged, adapter)) => {
                    selected_adapter = Some(adapter);
                    Some(staged)
                }
                None => return,
            }
        }
    };
    let mut staged = match selected_staged {
        Some(staged) => staged,
        None => match &config.provider {
            None => match compare_pinned_sources(&ctx.goal, &pin0, &pin1) {
                Ok(s) => s,
                Err(_) => {
                    let _ = store.settle_run_terminal(
                        run_id,
                        RunState::Failed,
                        "internal_error",
                        Vec::new(),
                    );
                    return;
                }
            },
            Some(adapter) => {
                if store.is_run_cancel_requested(run_id) || *shutdown_rx.borrow() {
                    if store.is_run_cancel_requested(run_id) {
                        let _ = store.settle_run_terminal(
                            run_id,
                            RunState::Cancelled,
                            "stop_requested",
                            Vec::new(),
                        );
                    }
                    return;
                }
                let store_for_cancel = store.clone();
                let notify_for_cancel = Arc::clone(work_notify);
                let mut shutdown_for_cancel = shutdown_rx.clone();
                let cancel_fut = async move {
                    loop {
                        if store_for_cancel.is_run_cancel_requested(run_id)
                            || *shutdown_for_cancel.borrow()
                        {
                            return;
                        }
                        let notified = notify_for_cancel.notified();
                        tokio::pin!(notified);
                        tokio::select! {
                            biased;
                            _ = wait_shutdown(&mut shutdown_for_cancel) => return,
                            _ = &mut notified => {}
                            _ = tokio::time::sleep(Duration::from_millis(15)) => {}
                        }
                    }
                };
                let result = tokio::runtime::Handle::current().block_on(
                    adapter.compare_pinned_sources(run_id, &ctx.goal, &pin0, &pin1, cancel_fut),
                );
                // Re-check Stop after the provider returns so any late output is discarded.
                if store.is_run_cancel_requested(run_id) {
                    let _ = store.settle_run_terminal(
                        run_id,
                        RunState::Cancelled,
                        "stop_requested",
                        Vec::new(),
                    );
                    return;
                }
                if *shutdown_rx.borrow() || store.is_closed() {
                    return;
                }
                match result {
                    Ok(s) => s,
                    Err(ProviderError::Cancelled) => {
                        let _ = store.settle_run_terminal(
                            run_id,
                            RunState::Cancelled,
                            "stop_requested",
                            Vec::new(),
                        );
                        return;
                    }
                    Err(err) => {
                        if let Some(ref diag) = config.diagnostics {
                            crate::diagnostics::emit_provider_failure(diag, err.outcome_reason());
                        }
                        let _ = store.settle_run_terminal(
                            run_id,
                            RunState::Failed,
                            err.outcome_reason(),
                            Vec::new(),
                        );
                        return;
                    }
                }
            }
        },
    };

    // 6. Transition running -> verifying.
    match store.transition_run(
        run_id,
        RunState::Verifying,
        EventKind::StateChanged,
        None,
        None,
    ) {
        Ok(_) => {}
        Err(_) => {
            if let Some(adapter) = &selected_adapter {
                post_run_boundary_changed(store, adapter.as_ref(), run_id);
            }
            let _ = store.settle_run_terminal(
                run_id,
                RunState::Cancelled,
                "stop_requested",
                Vec::new(),
            );
            return;
        }
    }

    config
        .execution
        .reach(run_id, DispatchPoint::AfterVerifyingEntered);

    // Post-run boundary check: the attempt's whole process tree has exited, the run is
    // `verifying` and nothing is published yet.
    if let Some(adapter) = &selected_adapter {
        if post_run_boundary_changed(store, adapter.as_ref(), run_id) {
            let _ = store.settle_verifying_outcome(run_id, true, vec![boundary_check_failed()]);
            return;
        }
    }

    if let Some(hooks) = &config.hooks {
        hooks.before_verify(run_id, &mut staged);
    }

    // 7. Independent Core verification.
    let verification = verify_staged_comparison(&ctx.goal, &[pin0, pin1], &staged);
    if !verification.passed {
        let _ = store.settle_run_terminal(
            run_id,
            RunState::Failed,
            "check_failed",
            verification.checks,
        );
        return;
    }

    if let Some(hooks) = &config.hooks {
        hooks.before_intent(run_id);
    }

    // 8. Record publication intent BEFORE moving bytes.
    let target_ref_id = Uuid::new_v4();
    let target_rel_path = format!("artifacts/{run_id}/{target_ref_id}.md");
    let target_full_path = data_root
        .join("artifacts")
        .join(run_id.to_string())
        .join(format!("{target_ref_id}.md"));

    if store
        .record_publication_intent(
            run_id,
            target_ref_id,
            &target_rel_path,
            &staged.report_sha256,
            &verification.checks,
            &verification.evidence,
            ctx.selected_option_id.as_deref(),
        )
        .is_err()
    {
        let _ = store.settle_run_terminal(
            run_id,
            RunState::Cancelled,
            "stop_requested",
            verification.checks,
        );
        return;
    }

    if let Some(hooks) = &config.hooks {
        hooks.before_publish(run_id, &target_full_path);
    }

    // 9. Stage bytes on same volume and execute no-replace publication with proven ownership.
    let published_identity = match publish_report_no_replace(
        data_root,
        run_id,
        target_ref_id,
        &target_full_path,
        &staged.report_bytes,
    ) {
        Ok(identity) => identity,
        Err(_) => {
            let _ = store.settle_publication_ambiguous(run_id);
            return;
        }
    };

    if let Some(hooks) = &config.hooks {
        hooks.after_publish_before_ownership(run_id, &target_full_path);
    }

    if store
        .record_published_ownership(run_id, published_identity)
        .is_err()
    {
        return;
    }

    if let Some(hooks) = &config.hooks {
        hooks.before_final_receipt(run_id);
    }

    // 10. Final atomic commit cutoff (Stop vs grant vs receipt).
    let _ = store.commit_final_report_receipt(
        run_id,
        &ctx.project_id,
        target_ref_id,
        &target_rel_path,
        &staged.report_sha256,
        staged.report_bytes.len() as i64,
        published_identity,
    );

    if let Some(hooks) = &config.hooks {
        hooks.after_final_receipt(run_id);
    }
}

fn settle_authority_loss(store: &StateStore, run_id: Uuid, loss: AuthorityLoss) {
    let (state, reason) = loss.terminal();
    let _ = store.settle_run_terminal(run_id, state, reason, Vec::new());
}

/// Runs the adapter's post-run boundary comparison. A change expires the adapter's readiness
/// whatever the outcome, so later admissions return `readiness_stale`.
fn post_run_boundary_changed(
    store: &StateStore,
    adapter: &dyn crate::execution::ExecutionAdapter,
    run_id: Uuid,
) -> bool {
    let changed =
        adapter.post_run_boundary_check(run_id) == crate::execution::BoundaryCheck::Changed;
    if changed {
        let _ = store.exec_invalidate_readiness(adapter.adapter_kind());
    }
    changed
}

/// Redacted evidence for a failed post-run boundary check: no observed values.
fn boundary_check_failed() -> apollo_core::wire::Check {
    apollo_core::wire::Check {
        code: "cli_boundary_unchanged".to_string(),
        status: "failed".to_string(),
        evidence: Vec::new(),
        extra: Default::default(),
    }
}

/// Drives one profile-selected attempt through the durable dispatch protocol. Returns the staged
/// comparison to verify, or `None` when the run was settled (or the service is shutting down).
#[allow(clippy::too_many_arguments)]
fn dispatch_selected(
    store: &StateStore,
    data_root: &Path,
    run_id: Uuid,
    goal: &str,
    inputs: [&PinnedSource; 2],
    info: ExecDispatchInfo,
    config: &ExecutorConfig,
    shutdown_rx: &watch::Receiver<bool>,
) -> Option<(
    StagedComparison,
    Arc<dyn crate::execution::ExecutionAdapter>,
)> {
    // A durable marker already exists: automatic redispatch is forbidden. Recovery owns it.
    if info.dispatched {
        return None;
    }
    let exec = &config.execution;
    exec.reach(run_id, DispatchPoint::BeforeDispatchCommit);
    let decision = match store.commit_may_dispatch(run_id, &|| {
        exec.reach(run_id, DispatchPoint::InsideDispatchTx)
    }) {
        Ok(decision) => decision,
        Err(_) => return None,
    };
    let (profile, pinned_adapter_version) = match decision {
        DispatchDecision::Denied { .. } => return None,
        DispatchDecision::Authorized {
            profile,
            pinned_adapter_version,
        } => (profile, pinned_adapter_version),
    };

    // Post-commit, before any per-run input is written.
    exec.reach(run_id, DispatchPoint::AfterDispatchCommit);
    if let Some(loss) = store.authority_loss(run_id) {
        let _ = store.abort_dispatch(run_id);
        settle_authority_loss(store, run_id, loss);
        return None;
    }
    if *shutdown_rx.borrow() || store.is_closed() {
        return None;
    }

    let Some(adapter) = exec.adapters.get(profile.adapter_kind) else {
        let _ = store.abort_dispatch(run_id);
        let _ = store.settle_run_terminal(
            run_id,
            RunState::Failed,
            "capability_unavailable",
            Vec::new(),
        );
        return None;
    };

    // The adapter re-checks the pinned readiness binding before any per-run input exists. Its
    // evidence (such as a locked executable image) is held until `execute` returns.
    let gate = match adapter.verify_dispatch_gate(&DispatchGateRequest {
        run_id,
        profile: &profile,
        pinned_readiness_fingerprint: &info.readiness_fingerprint,
        pinned_adapter_version: pinned_adapter_version.as_deref(),
    }) {
        Ok(gate) => gate,
        Err(reason) => {
            settle_refused(store, run_id, reason);
            return None;
        }
    };

    // The private credential is resolved only for the pinned connection of an authorized
    // attempt, before any per-run input or socket exists.
    let credential = if adapter.requires_credential() {
        match resolve_pinned_credential(store, data_root, run_id, &profile) {
            Some(credential) => Some(credential),
            None => {
                drop(gate);
                settle_refused(store, run_id, "not_signed_in");
                return None;
            }
        }
    } else {
        None
    };

    // Materialize per-run inputs only now: the marker is durable and authority was just re-read.
    let work_dir = data_root.join("tmp").join(format!("exec-{run_id}"));
    let materialized = std::fs::create_dir_all(&work_dir)
        .and_then(|_| std::fs::write(work_dir.join("goal.txt"), goal.as_bytes()))
        .and_then(|_| std::fs::write(work_dir.join("input-0.md"), &inputs[0].bytes))
        .and_then(|_| std::fs::write(work_dir.join("input-1.md"), &inputs[1].bytes));
    if materialized.is_err() {
        let _ = std::fs::remove_dir_all(&work_dir);
        let _ = store.abort_dispatch(run_id);
        let _ = store.settle_run_terminal(run_id, RunState::Failed, "internal_error", Vec::new());
        return None;
    }

    exec.reach(run_id, DispatchPoint::AfterMaterialization);
    if let Some(loss) = store.authority_loss(run_id) {
        let _ = std::fs::remove_dir_all(&work_dir);
        let _ = store.abort_dispatch(run_id);
        settle_authority_loss(store, run_id, loss);
        return None;
    }
    if *shutdown_rx.borrow() || store.is_closed() {
        let _ = std::fs::remove_dir_all(&work_dir);
        let _ = store.abort_dispatch(run_id);
        return None;
    }

    let cancel =
        || *shutdown_rx.borrow() || store.is_closed() || store.authority_loss(run_id).is_some();
    let request = DispatchRequest {
        run_id,
        profile: &profile,
        goal,
        inputs,
        work_dir: &work_dir,
        timeout: Duration::from_millis(profile.bounds.timeout_ms.max(1) as u64),
        gate: gate.as_ref(),
        credential: credential.as_ref(),
    };
    let result = adapter.execute(&request, &cancel);
    drop(credential);
    drop(gate);
    let _ = std::fs::remove_dir_all(&work_dir);
    if result.is_err() {
        post_run_boundary_changed(store, adapter.as_ref(), run_id);
    }

    let record_failure_side_effects =
        |usage: Option<&apollo_core::execution::UsageObservation>,
         resolved: Option<&apollo_core::execution::ResolvedIdentity>| {
            if let Some(resolved) = resolved {
                let _ = store.record_resolved_execution(
                    run_id,
                    resolved,
                    None,
                    apollo_core::execution::ControlVerification::Unverified,
                    apollo_core::execution::ControlVerification::Unverified,
                );
            }
            if let Some(usage) = usage {
                let _ = store.record_usage_observation(run_id, usage);
            }
        };

    match result {
        Ok(output) => {
            let _ = store.record_resolved_execution(
                run_id,
                &output.resolved,
                output.provider_request_id.as_deref(),
                output.working_dir_isolated,
                output.env_minimized,
            );
            let _ = store.record_usage_observation(run_id, &output.usage);
            exec.reach(run_id, DispatchPoint::AfterUsageObserved);
            if store.is_closed() || *shutdown_rx.borrow() {
                return None;
            }
            if let Some(loss) = store.authority_loss(run_id) {
                post_run_boundary_changed(store, adapter.as_ref(), run_id);
                settle_authority_loss(store, run_id, loss);
                return None;
            }
            Some((output.staged, adapter))
        }
        Err(DispatchError::Cancelled { usage }) => {
            record_failure_side_effects(usage.as_ref(), None);
            if store.is_closed() {
                return None;
            }
            match store.authority_loss(run_id) {
                Some(loss) => settle_authority_loss(store, run_id, loss),
                None if *shutdown_rx.borrow() => {}
                None => {
                    let _ = store.settle_run_terminal(
                        run_id,
                        RunState::Cancelled,
                        "stop_requested",
                        Vec::new(),
                    );
                }
            }
            None
        }
        Err(DispatchError::Failed {
            reason,
            usage,
            resolved,
        }) => {
            record_failure_side_effects(usage.as_ref(), resolved.as_ref());
            if store.is_closed() {
                return None;
            }
            match store.authority_loss(run_id) {
                Some(loss) => settle_authority_loss(store, run_id, loss),
                None => {
                    let _ = store.settle_run_terminal(run_id, RunState::Failed, reason, Vec::new());
                }
            }
            None
        }
        Err(DispatchError::Refused { reason }) => {
            settle_refused(store, run_id, reason);
            None
        }
        // Unproven absence outranks Stop and authority loss: the slot stays held and retry is
        // blocked until a later proof resolves the effect.
        Err(DispatchError::EffectUnresolved {
            usage, resolved, ..
        }) => {
            record_failure_side_effects(usage.as_ref(), resolved.as_ref());
            if !store.is_closed() {
                let _ = store.exec_settle_effect_unresolved(run_id);
            }
            None
        }
    }
}

fn resolve_pinned_credential(
    store: &StateStore,
    data_root: &Path,
    run_id: Uuid,
    profile: &crate::execution::ProfileRecord,
) -> Option<crate::credentials::Credential> {
    let binding = profile
        .connection_id
        .as_deref()
        .and_then(|id| store.exec_credential_binding(id).ok().flatten());
    let result = match &binding {
        Some(binding) => crate::credentials::resolve_credential(data_root, binding),
        None => Err(crate::credentials::CredentialError::NotConfigured),
    };
    match result {
        Ok(credential) => Some(credential),
        Err(err) => {
            tracing::warn!(%run_id, reason = "not_signed_in", category = ?err, "credential unavailable at dispatch");
            None
        }
    }
}

/// Settles an attempt refused before any per-run input reached a process: the dispatch is
/// aborted (usage released) and the run fails with `reason` unless authority was lost first.
fn settle_refused(store: &StateStore, run_id: Uuid, reason: &'static str) {
    if store.is_closed() {
        return;
    }
    let _ = store.abort_dispatch(run_id);
    match store.authority_loss(run_id) {
        Some(loss) => settle_authority_loss(store, run_id, loss),
        None => {
            let _ = store.settle_run_terminal(run_id, RunState::Failed, reason, Vec::new());
        }
    }
}

fn find_pinned_by_order(
    records: &[PinnedEvidenceRecord],
    order: i64,
) -> Option<&PinnedEvidenceRecord> {
    records
        .iter()
        .find(|r| r.kind == "source_snapshot" && r.source_order == Some(order))
}

fn load_pinned_source_from_record(
    data_root: &Path,
    rec: &PinnedEvidenceRecord,
) -> Result<PinnedSource, anyhow::Error> {
    let bytes = read_retained_blob(data_root, &rec.storage_rel_path)?;
    if sha256_hex(&bytes) != rec.sha256 {
        anyhow::bail!("pinned evidence digest mismatch for {}", rec.ref_id);
    }
    Ok(PinnedSource {
        ref_id: rec.ref_id,
        source_id: rec.source_id.clone().unwrap_or_default(),
        source_order: rec.source_order.unwrap_or(0),
        sha256: rec.sha256.clone(),
        media_type: MEDIA_TYPE_MARKDOWN.to_string(),
        bytes,
        file_identity: rec.file_identity,
    })
}

/// Stages report bytes under `<data_root>/staging/` on the same volume, captures its Windows
/// file identity, moves it to `target_full_path` using a no-replace same-volume primitive
/// (`MoveFileExW` without `MOVEFILE_REPLACE_EXISTING` or `MOVEFILE_COPY_ALLOWED`), and
/// verifies that the published destination handle retains that exact Windows file identity.
pub fn publish_report_no_replace(
    data_root: &Path,
    run_id: Uuid,
    target_ref_id: Uuid,
    target_full_path: &Path,
    bytes: &[u8],
) -> Result<Option<WindowsFileIdentity>, anyhow::Error> {
    let staging_path = data_root
        .join("staging")
        .join(format!("{run_id}-{target_ref_id}.md.tmp"));

    if let Some(parent) = target_full_path.parent() {
        #[cfg(windows)]
        {
            apollo_client::profile::win::create_protected_directory(parent)
                .map_err(|e| anyhow::anyhow!("create artifact dir: {e}"))?;
        }
        #[cfg(not(windows))]
        {
            std::fs::create_dir_all(parent)?;
        }
    }

    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use std::os::windows::io::AsRawHandle;
        use windows::core::PCWSTR;
        use windows::Win32::Foundation::{CloseHandle, HANDLE};
        use windows::Win32::Storage::FileSystem::{
            CreateFileW, GetFileInformationByHandle, MoveFileExW, BY_HANDLE_FILE_INFORMATION,
            FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
            FILE_GENERIC_READ, FILE_SHARE_DELETE, FILE_SHARE_READ, MOVE_FILE_FLAGS, OPEN_EXISTING,
        };

        let mut staged_file = apollo_client::profile::win::create_new_protected_file(&staging_path)
            .map_err(|e| anyhow::anyhow!("create staged report: {e}"))?;
        staged_file.write_all(bytes)?;
        staged_file.sync_all()?;

        let staged_identity = unsafe {
            let mut info = BY_HANDLE_FILE_INFORMATION::default();
            GetFileInformationByHandle(HANDLE(staged_file.as_raw_handle()), &mut info)
                .map_err(|e| anyhow::anyhow!("stat staged report: {e}"))?;
            WindowsFileIdentity {
                volume_serial: info.dwVolumeSerialNumber,
                file_index_high: info.nFileIndexHigh,
                file_index_low: info.nFileIndexLow,
            }
        };
        drop(staged_file);

        let src_wide: Vec<u16> = staging_path.as_os_str().encode_wide().chain([0]).collect();
        let dst_wide: Vec<u16> = target_full_path
            .as_os_str()
            .encode_wide()
            .chain([0])
            .collect();

        // MOVE_FILE_FLAGS(0): strictly NO replace and NO cross-volume copy.
        let move_res = unsafe {
            MoveFileExW(
                PCWSTR(src_wide.as_ptr()),
                PCWSTR(dst_wide.as_ptr()),
                MOVE_FILE_FLAGS(0),
            )
        };
        if let Err(err) = move_res {
            let _ = std::fs::remove_file(&staging_path);
            anyhow::bail!("no-replace publish failed (destination exists or unprovable): {err}");
        }

        // Verify ownership identity on the published destination handle.
        let verified_identity = unsafe {
            let handle = CreateFileW(
                PCWSTR(dst_wide.as_ptr()),
                FILE_GENERIC_READ.0,
                FILE_SHARE_READ | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_OPEN_REPARSE_POINT,
                None,
            )
            .map_err(|e| anyhow::anyhow!("reopen published artifact: {e}"))?;
            let mut info = BY_HANDLE_FILE_INFORMATION::default();
            let stat_res = GetFileInformationByHandle(handle, &mut info);
            let _ = CloseHandle(handle);
            stat_res.map_err(|e| anyhow::anyhow!("stat published artifact: {e}"))?;
            if info.dwFileAttributes & (FILE_ATTRIBUTE_REPARSE_POINT.0 | FILE_ATTRIBUTE_DIRECTORY.0)
                != 0
            {
                anyhow::bail!("published destination is not a regular file");
            }
            WindowsFileIdentity {
                volume_serial: info.dwVolumeSerialNumber,
                file_index_high: info.nFileIndexHigh,
                file_index_low: info.nFileIndexLow,
            }
        };

        if verified_identity != staged_identity {
            anyhow::bail!("published destination file identity does not match staged file");
        }
        Ok(Some(verified_identity))
    }

    #[cfg(not(windows))]
    {
        if target_full_path.exists() {
            anyhow::bail!("destination already exists");
        }
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&staging_path)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        std::fs::hard_link(&staging_path, target_full_path)?;
        let _ = std::fs::remove_file(&staging_path);
        Ok(None)
    }
}
