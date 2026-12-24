//! Reviewed report runs (workflows contract, WF1.1): schema v9, two-step admission and spend,
//! per-step dispatch markers and receipts, terminal sweeps and the single publication
//! transaction shared with the Files store (documents policy P1).

use apollo_core::documents::{DocumentEvidenceRef, GrantAtCapture, RevisionRef, RunEvidence};
use apollo_core::execution::{
    check_caps, estimate_reservation, period_key, settle_usage, AccountIdentity, AccountStatus,
    AdapterKind, CapLimits, DispatchEvidence, ExecutionError, ExecutionReceipt, MeasurementStatus,
    MeterUnit, PinnedInput, ReceiptControls, RequestedIdentity, ResolvedIdentity, UsageAmounts,
    UsageObservation, UsageReceipt, UsageStatus,
};
use apollo_core::runs::{build_event, EventKind, RunError};
use apollo_core::sources::sha256_hex;
use apollo_core::wire::{ArtifactRef, Check, EvidenceRef, Outcome, RunState, TerminalOutcomeState};
use apollo_core::workflows::{
    canonical_json, Consumes, PinnedDestination, PublicationReceipt, ReviewVerdict,
    ReviewedReportRun, ReviewedReportSelection, StepName, StepReceipt, StepState, WriterDraft,
};
use chrono::{DateTime, Utc};
use rusqlite::{params, OptionalExtension};
use uuid::Uuid;

use super::{
    check_destination_and_readiness_in_tx, controls_for_admission, internal, ledger_in_tx,
    load_profile_in_tx, load_readiness_in_tx, load_scope_in_tx, parse_usage_amounts,
    readiness_is_fresh, rfc3339, AdmitFailure,
};
use crate::store::{check_task_grants_active_in_tx, read_snapshot_in_tx, StateStore};

pub(crate) const V9_SQL: &str = "
CREATE TABLE IF NOT EXISTS wf_runs (
    run_id TEXT PRIMARY KEY REFERENCES runs(run_id),
    project_id TEXT NOT NULL,
    selection_json TEXT NOT NULL,
    workspace_id TEXT NOT NULL,
    collection_id TEXT NOT NULL,
    draft_json TEXT,
    draft_bytes BLOB,
    verdict_json TEXT,
    verdict_ref_id TEXT,
    checks_json TEXT NOT NULL DEFAULT '[]',
    published_json TEXT,
    publication_json TEXT,
    created_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS wf_steps (
    run_id TEXT NOT NULL REFERENCES runs(run_id),
    step TEXT NOT NULL CHECK (step IN ('write', 'review')),
    profile_id TEXT NOT NULL,
    profile_revision INTEGER NOT NULL,
    revision_pinned INTEGER NOT NULL,
    adapter_kind TEXT NOT NULL,
    destination_id TEXT NOT NULL,
    approved_revision INTEGER NOT NULL,
    connection_id TEXT,
    requested_model TEXT,
    tool_policy TEXT NOT NULL,
    budget_scope TEXT NOT NULL,
    account_status TEXT NOT NULL,
    account_fingerprint TEXT,
    readiness_fingerprint TEXT NOT NULL,
    controls_json TEXT NOT NULL,
    state TEXT NOT NULL DEFAULT 'pending'
        CHECK (state IN ('pending', 'running', 'succeeded', 'failed', 'skipped', 'cancelled')),
    input_sha256 TEXT,
    output_sha256 TEXT,
    receipt_sha256 TEXT,
    receipt_json TEXT,
    resolved_json TEXT,
    provider_request_id TEXT,
    may_dispatch_at TEXT,
    effect_state TEXT NOT NULL DEFAULT 'none'
        CHECK (effect_state IN ('none', 'dispatched', 'unresolved', 'resolved')),
    reservation_id TEXT NOT NULL,
    period_key TEXT NOT NULL,
    meter_unit TEXT NOT NULL,
    reservation_status TEXT NOT NULL DEFAULT 'reserved',
    measurement_status TEXT NOT NULL DEFAULT 'not_applicable',
    reserved_json TEXT NOT NULL,
    actual_json TEXT,
    observation_json TEXT,
    charge_tokens INTEGER NOT NULL,
    charge_cost_micros INTEGER NOT NULL,
    charge_requests INTEGER NOT NULL,
    slot_held INTEGER NOT NULL,
    PRIMARY KEY (run_id, step)
);
INSERT INTO meta (key, value) VALUES ('db_schema_version', '9')
    ON CONFLICT(key) DO UPDATE SET value = excluded.value;
";

/// Facts admission needs beyond the shared submit transaction.
pub(crate) struct WfAdmit<'a> {
    pub run_id: &'a str,
    pub project_id: &'a str,
    pub goal_chars: usize,
    pub now: DateTime<Utc>,
    pub selection: &'a ReviewedReportSelection,
}

fn refuse(err: ExecutionError) -> AdmitFailure {
    AdmitFailure::Execution(err)
}

/// The project's `reports` collection in the bound workspace, created on first use.
fn reports_collection_in_tx(
    tx: &rusqlite::Transaction<'_>,
    project_id: &str,
) -> Result<(Uuid, Uuid), AdmitFailure> {
    let bound: Option<Option<String>> = tx
        .query_row(
            "SELECT workspace_id FROM workspace_binding WHERE singleton = 1",
            [],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| AdmitFailure::Internal(format!("read workspace binding: {e}")))?;
    let Some(Some(workspace_id)) = bound else {
        return Err(refuse(ExecutionError::WorkspaceUnselected(
            "no workspace is selected".into(),
        )));
    };
    let running: Option<String> = tx
        .query_row(
            "SELECT operation_id FROM workspace_operations
             WHERE state = 'running' AND kind IN ('relocate', 'restore')",
            [],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| AdmitFailure::Internal(format!("read workspace operations: {e}")))?;
    if running.is_some() {
        return Err(refuse(ExecutionError::WorkspaceUnavailable(
            "a workspace relocate or restore is running".into(),
        )));
    }
    let workspace_id = Uuid::parse_str(&workspace_id)
        .map_err(|e| AdmitFailure::Internal(format!("corrupt workspace id: {e}")))?;
    let path = format!(
        "files/projects/{}/reports",
        crate::workspace::docs::project_segment(project_id)
    );
    let collection_id = crate::workspace::docs::insert_collection(
        tx,
        workspace_id,
        apollo_core::documents::CollectionKind::ProjectFiles,
        apollo_core::documents::CollectionRole::Reports,
        Some(project_id),
        &path,
    )
    .map_err(|e| AdmitFailure::Internal(format!("ensure reports collection: {}", e.message())))?;
    Ok((workspace_id, collection_id))
}

fn path_occupant_in_tx(
    tx: &rusqlite::Transaction<'_>,
    collection_id: Uuid,
    path: &str,
) -> Result<Option<String>, RunError> {
    tx.query_row(
        "SELECT document_id FROM doc_documents
         WHERE collection_id = ?1 AND state = 'active' AND path = ?2 COLLATE NOCASE",
        params![collection_id.to_string(), path],
        |r| r.get(0),
    )
    .optional()
    .map_err(|e| internal("check report path", e))
}

fn approved_revision_in_tx(
    tx: &rusqlite::Transaction<'_>,
    project_id: &str,
    destination_id: &str,
) -> Result<Option<i64>, RunError> {
    tx.query_row(
        "SELECT approved_revision FROM exec_destination_approvals
         WHERE project_id = ?1 AND destination_id = ?2 AND approved = 1",
        params![project_id, destination_id],
        |r| r.get(0),
    )
    .optional()
    .map_err(|e| internal("load destination approval", e))
}

/// The ledger without this run's own slot. The Writer's slot already counts the run in its
/// scope, and the Reviewer never runs beside it, so the Reviewer needs no second slot there.
fn own_slot_excluded(
    tx: &rusqlite::Transaction<'_>,
    run_id: &str,
    scope: &str,
    profile_id: Option<&str>,
    mut totals: apollo_core::execution::LedgerTotals,
) -> Result<apollo_core::execution::LedgerTotals, AdmitFailure> {
    let held: i64 = tx
        .query_row(
            "SELECT COUNT(*) FROM wf_steps
             WHERE run_id = ?1 AND budget_scope = ?2 AND slot_held = 1
               AND (?3 IS NULL OR profile_id = ?3)",
            params![run_id, scope, profile_id],
            |r| r.get(0),
        )
        .map_err(|e| AdmitFailure::Internal(format!("count own slot: {e}")))?;
    if held > 0 {
        totals.active_slots -= 1;
    }
    Ok(totals)
}

/// Admits a reviewed report run in the shared submit/retry writer transaction (contract
/// section 3): workspace and report path, both profiles, destinations and the spend
/// reservation for both steps. Performs zero process, network or per-run file effects.
pub(crate) fn admit_reviewed_report_in_tx(
    tx: &rusqlite::Transaction<'_>,
    a: &WfAdmit<'_>,
) -> Result<(), AdmitFailure> {
    let (workspace_id, collection_id) = reports_collection_in_tx(tx, a.project_id)?;
    if let Some(document_id) = path_occupant_in_tx(tx, collection_id, &a.selection.report.path)? {
        return Err(refuse(ExecutionError::PathOccupied(format!(
            "document {document_id} is active at {}",
            a.selection.report.path
        ))));
    }

    let mut estimates: Vec<UsageAmounts> = Vec::with_capacity(2);
    for (step, selection) in [
        (StepName::Write, &a.selection.writer),
        (StepName::Review, &a.selection.reviewer),
    ] {
        let profile = load_profile_in_tx(tx, &selection.profile_id, None)?
            .ok_or_else(|| ExecutionError::ProfileNotFound(selection.profile_id.clone()))?;
        if !profile.enabled {
            return Err(ExecutionError::ProfileDisabled(selection.profile_id.clone()).into());
        }
        if let Some(rev) = selection.profile_revision {
            if profile.profile_revision != rev {
                return Err(ExecutionError::ProfileRevisionMismatch(format!(
                    "profile {} is at revision {}, pinned {rev}",
                    profile.profile_id, profile.profile_revision
                ))
                .into());
            }
        }
        if profile.tool_policy != "disabled" {
            return Err(ExecutionError::CapabilityUnavailable(format!(
                "profile {} must have tool_policy disabled",
                profile.profile_id
            ))
            .into());
        }
        let readiness =
            check_destination_and_readiness_in_tx(tx, a.project_id, &profile, a.now, None)?;
        let approved_revision = approved_revision_in_tx(tx, a.project_id, &profile.destination_id)?
            .ok_or_else(|| {
                ExecutionError::DestinationNotApproved(profile.destination_id.clone())
            })?;

        let scope = load_scope_in_tx(tx, &profile.budget_scope)?
            .ok_or_else(|| AdmitFailure::Internal("budget scope missing".into()))?;
        let meter = profile.adapter_kind.meter_unit();
        let reservation = estimate_reservation(
            meter,
            a.goal_chars,
            profile.bounds.max_output_tokens,
            readiness.observation.cost_rates.as_ref(),
        );
        let period = period_key(a.now);
        check_caps(
            "budget scope",
            own_slot_excluded(
                tx,
                a.run_id,
                &scope.budget_scope,
                None,
                ledger_in_tx(tx, &scope.budget_scope, &period, None)?,
            )?,
            CapLimits {
                max_concurrency: Some(scope.max_concurrency),
                token_cap: scope.period_token_cap,
                cost_cap: scope.period_cost_micros_usd_cap,
                request_cap: scope.period_request_cap,
            },
            &reservation,
        )?;
        if let Some(sub) = &profile.bounds.sub_caps {
            check_caps(
                "profile",
                own_slot_excluded(
                    tx,
                    a.run_id,
                    &scope.budget_scope,
                    Some(&profile.profile_id),
                    ledger_in_tx(tx, &scope.budget_scope, &period, Some(&profile.profile_id))?,
                )?,
                CapLimits {
                    max_concurrency: sub.max_concurrency,
                    token_cap: sub.period_token_cap,
                    cost_cap: sub.period_cost_micros_usd_cap,
                    request_cap: sub.period_request_cap,
                },
                &reservation,
            )?;
        }

        let controls = controls_for_admission(
            profile.adapter_kind,
            &readiness.observation.required_controls,
        );
        let controls_json = serde_json::to_string(&controls)
            .map_err(|e| AdmitFailure::Internal(format!("encode controls: {e}")))?;
        let reserved_json = serde_json::to_string(&reservation)
            .map_err(|e| AdmitFailure::Internal(format!("encode reservation: {e}")))?;
        let account = &readiness.observation.account_identity;
        tx.execute(
            "INSERT INTO wf_steps (
                 run_id, step, profile_id, profile_revision, revision_pinned, adapter_kind,
                 destination_id, approved_revision, connection_id, requested_model, tool_policy,
                 budget_scope, account_status, account_fingerprint, readiness_fingerprint,
                 controls_json, reservation_id, period_key, meter_unit, reserved_json,
                 charge_tokens, charge_cost_micros, charge_requests, slot_held
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16,
                       ?17, ?18, ?19, ?20, ?21, ?22, ?23, 1)",
            params![
                a.run_id,
                step.as_str(),
                &profile.profile_id,
                profile.profile_revision,
                selection.profile_revision.is_some() as i64,
                profile.adapter_kind.as_str(),
                &profile.destination_id,
                approved_revision,
                &profile.connection_id,
                &profile.requested_model,
                &profile.tool_policy,
                &profile.budget_scope,
                if account.status == AccountStatus::Verified {
                    "verified"
                } else {
                    "unknown"
                },
                &account.fingerprint,
                &readiness.fingerprint,
                &controls_json,
                Uuid::new_v4().to_string(),
                &period,
                meter.as_str(),
                &reserved_json,
                reservation.total_tokens.unwrap_or(0),
                reservation.cost_micros_usd.unwrap_or(0),
                reservation.requests.unwrap_or(0),
            ],
        )
        .map_err(|e| AdmitFailure::Internal(format!("insert workflow step: {e}")))?;
        estimates.push(reservation);
    }

    check_spend_bound(a.selection, &estimates)?;

    let selection_json = serde_json::to_string(a.selection)
        .map_err(|e| AdmitFailure::Internal(format!("encode workflow selection: {e}")))?;
    tx.execute(
        "INSERT INTO wf_runs (run_id, project_id, selection_json, workspace_id, collection_id,
             created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            a.run_id,
            a.project_id,
            selection_json,
            workspace_id.to_string(),
            collection_id.to_string(),
            rfc3339(a.now),
        ],
    )
    .map_err(|e| AdmitFailure::Internal(format!("insert workflow run: {e}")))?;
    Ok(())
}

/// The workflow bound applies to the sum of both steps (contract section 5).
fn check_spend_bound(
    selection: &ReviewedReportSelection,
    amounts: &[UsageAmounts],
) -> Result<(), ExecutionError> {
    if let Some(max) = selection.spend.max_total_tokens {
        let total: i64 = amounts.iter().map(|a| a.total_tokens.unwrap_or(0)).sum();
        if total > max {
            return Err(ExecutionError::UsageCapReached(format!(
                "workflow token bound {max} would be exceeded"
            )));
        }
    }
    if let Some(max) = selection.spend.max_cost_micros_usd {
        let mut total = 0i64;
        for a in amounts {
            match (a.cost_micros_usd, a.total_tokens) {
                (Some(cost), _) => total = total.saturating_add(cost),
                (None, Some(_)) => {
                    return Err(ExecutionError::UsageCapReached(
                        "workflow cost bound cannot be evaluated without a cost estimate".into(),
                    ))
                }
                (None, None) => {}
            }
        }
        if total > max {
            return Err(ExecutionError::UsageCapReached(format!(
                "workflow cost bound {max} would be exceeded"
            )));
        }
    }
    Ok(())
}

/// The selection of a prior reviewed report attempt, for retry.
pub(crate) fn prior_selection_in_tx(
    tx: &rusqlite::Transaction<'_>,
    run_id: &str,
) -> Result<Option<ReviewedReportSelection>, RunError> {
    let raw: Option<String> = tx
        .query_row(
            "SELECT selection_json FROM wf_runs WHERE run_id = ?1",
            params![run_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| internal("load workflow selection", e))?;
    raw.map(|json| serde_json::from_str(&json).map_err(|e| internal("decode selection", e)))
        .transpose()
}

// ---------------------------------------------------------------------------------------------
// Reads
// ---------------------------------------------------------------------------------------------

/// One step's durable row.
#[derive(Debug, Clone)]
pub struct WfStepRow {
    pub step: StepName,
    pub profile_id: String,
    pub profile_revision: i64,
    pub adapter_kind: AdapterKind,
    pub destination_id: String,
    pub approved_revision: i64,
    pub budget_scope: String,
    pub state: StepState,
    pub input_sha256: Option<String>,
    pub output_sha256: Option<String>,
    pub receipt_sha256: Option<String>,
    pub dispatched: bool,
    pub readiness_fingerprint: String,
}

/// What a step's dispatch gate checks, read in the transaction that commits its marker: the
/// pinned profile revision, the readiness digest pinned at admission and the adapter version of
/// the readiness record that matched it.
#[derive(Debug, Clone)]
pub struct StepBinding {
    pub profile: crate::execution::ProfileRecord,
    pub readiness_fingerprint: String,
    pub adapter_version: Option<String>,
}

/// Everything the executor needs to drive one reviewed report run.
#[derive(Debug, Clone)]
pub struct WfContext {
    pub selection: ReviewedReportSelection,
    pub project_id: String,
    pub workspace_id: Uuid,
    pub collection_id: Uuid,
    pub write: WfStepRow,
    pub review: WfStepRow,
    pub draft: Option<(WriterDraft, Vec<u8>)>,
    pub verdict: Option<ReviewVerdict>,
    pub checks: Vec<Check>,
}

fn load_steps_in_tx(
    tx: &rusqlite::Transaction<'_>,
    run_id: &str,
) -> Result<Vec<WfStepRow>, RunError> {
    let mut stmt = tx
        .prepare(
            "SELECT step, profile_id, profile_revision, adapter_kind, destination_id,
                    approved_revision, budget_scope, state, input_sha256, output_sha256,
                    receipt_sha256, may_dispatch_at, readiness_fingerprint
             FROM wf_steps WHERE run_id = ?1
             ORDER BY CASE step WHEN 'write' THEN 0 ELSE 1 END",
        )
        .map_err(|e| internal("prepare workflow steps", e))?;
    let rows = stmt
        .query_map(params![run_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, i64>(5)?,
                r.get::<_, String>(6)?,
                r.get::<_, String>(7)?,
                r.get::<_, Option<String>>(8)?,
                r.get::<_, Option<String>>(9)?,
                r.get::<_, Option<String>>(10)?,
                r.get::<_, Option<String>>(11)?,
                r.get::<_, String>(12)?,
            ))
        })
        .map_err(|e| internal("query workflow steps", e))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| internal("collect workflow steps", e))?;
    rows.into_iter()
        .map(|row| {
            Ok(WfStepRow {
                step: StepName::parse(&row.0).ok_or_else(|| internal("corrupt step", &row.0))?,
                profile_id: row.1,
                profile_revision: row.2,
                adapter_kind: AdapterKind::parse(&row.3)
                    .ok_or_else(|| internal("corrupt adapter_kind", &row.3))?,
                destination_id: row.4,
                approved_revision: row.5,
                budget_scope: row.6,
                state: StepState::parse(&row.7)
                    .ok_or_else(|| internal("corrupt step state", &row.7))?,
                input_sha256: row.8,
                output_sha256: row.9,
                receipt_sha256: row.10,
                dispatched: row.11.is_some(),
                readiness_fingerprint: row.12,
            })
        })
        .collect()
}

#[allow(clippy::type_complexity)]
fn load_run_row_in_tx(
    tx: &rusqlite::Transaction<'_>,
    run_id: &str,
) -> Result<
    Option<(
        String,
        String,
        String,
        String,
        Option<String>,
        Option<Vec<u8>>,
        Option<String>,
        String,
        Option<String>,
    )>,
    RunError,
> {
    tx.query_row(
        "SELECT selection_json, project_id, workspace_id, collection_id, draft_json, draft_bytes,
                verdict_json, checks_json, published_json
         FROM wf_runs WHERE run_id = ?1",
        params![run_id],
        |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
                r.get(7)?,
                r.get(8)?,
            ))
        },
    )
    .optional()
    .map_err(|e| internal("load workflow run", e))
}

fn load_context_in_tx(
    tx: &rusqlite::Transaction<'_>,
    run_id: &str,
) -> Result<Option<WfContext>, RunError> {
    let Some(row) = load_run_row_in_tx(tx, run_id)? else {
        return Ok(None);
    };
    let mut steps = load_steps_in_tx(tx, run_id)?;
    if steps.len() != 2 {
        return Err(RunError::Internal(
            "workflow run must have two steps".into(),
        ));
    }
    let review = steps.pop().expect("two steps");
    let write = steps.pop().expect("two steps");
    let selection: ReviewedReportSelection =
        serde_json::from_str(&row.0).map_err(|e| internal("decode selection", e))?;
    let draft = match (row.4, row.5) {
        (Some(json), Some(bytes)) => Some((
            serde_json::from_str(&json).map_err(|e| internal("decode draft", e))?,
            bytes,
        )),
        _ => None,
    };
    let verdict = row
        .6
        .as_deref()
        .map(serde_json::from_str)
        .transpose()
        .map_err(|e| internal("decode verdict", e))?;
    Ok(Some(WfContext {
        selection,
        project_id: row.1,
        workspace_id: Uuid::parse_str(&row.2).map_err(|e| internal("corrupt workspace id", e))?,
        collection_id: Uuid::parse_str(&row.3).map_err(|e| internal("corrupt collection", e))?,
        write,
        review,
        draft,
        verdict,
        checks: serde_json::from_str(&row.7).map_err(|e| internal("decode checks", e))?,
    }))
}

/// The 1.1 `ReviewedReportRun` projection of a run, or `None` for another workflow.
pub(crate) fn projection_in_tx(
    tx: &rusqlite::Transaction<'_>,
    run_id: &str,
) -> Result<Option<ReviewedReportRun>, RunError> {
    let Some(row) = load_run_row_in_tx(tx, run_id)? else {
        return Ok(None);
    };
    let Some(ctx) = load_context_in_tx(tx, run_id)? else {
        return Ok(None);
    };
    let consumes_of = |review: &WfStepRow| -> Option<Consumes> {
        review.input_sha256.as_ref()?;
        Some(Consumes {
            step: StepName::Write,
            receipt_sha256: ctx.write.receipt_sha256.clone()?,
            output_sha256: ctx.write.output_sha256.clone()?,
        })
    };
    let receipt = |s: &WfStepRow, consumes: Option<Consumes>| StepReceipt {
        step: s.step,
        profile_id: s.profile_id.clone(),
        profile_revision: s.profile_revision,
        destination_id: s.destination_id.clone(),
        approved_revision: s.approved_revision,
        budget_scope: s.budget_scope.clone(),
        state: s.state,
        input_sha256: s.input_sha256.clone(),
        output_sha256: s.output_sha256.clone(),
        receipt_sha256: s.receipt_sha256.clone(),
        consumes,
    };
    let mut destinations: Vec<PinnedDestination> = Vec::new();
    for s in [&ctx.write, &ctx.review] {
        if !destinations
            .iter()
            .any(|d| d.destination_id == s.destination_id)
        {
            destinations.push(PinnedDestination {
                destination_id: s.destination_id.clone(),
                approved_revision: s.approved_revision,
            });
        }
    }
    let published: Option<RevisionRef> = row
        .8
        .as_deref()
        .map(serde_json::from_str)
        .transpose()
        .map_err(|e| internal("decode published", e))?;
    Ok(Some(ReviewedReportRun {
        kind: "reviewed_report".into(),
        report: ctx.selection.report.clone(),
        spend: ctx.selection.spend,
        destinations,
        steps: vec![
            receipt(&ctx.write, None),
            receipt(&ctx.review, consumes_of(&ctx.review)),
        ],
        checks: ctx.checks.clone(),
        verdict: ctx.verdict.as_ref().map(|v| v.verdict),
        published,
    }))
}

fn step_receipt_json_in_tx(
    tx: &rusqlite::Transaction<'_>,
    run_id: &str,
    step: StepName,
) -> Result<Option<String>, RunError> {
    tx.query_row(
        "SELECT receipt_json FROM wf_steps WHERE run_id = ?1 AND step = ?2",
        params![run_id, step.as_str()],
        |r| r.get::<_, Option<String>>(0),
    )
    .optional()
    .map(Option::flatten)
    .map_err(|e| internal("load step receipt", e))
}

/// Builds the `ExecutionReceipt` of one step from its row and its settled usage.
fn build_step_receipt_in_tx(
    tx: &rusqlite::Transaction<'_>,
    profile_str: &str,
    run_id: &str,
    step: StepName,
) -> Result<ExecutionReceipt, RunError> {
    #[allow(clippy::type_complexity)]
    let row: (
        String,
        i64,
        String,
        String,
        String,
        Option<String>,
        Option<String>,
        String,
        Option<String>,
        String,
        Option<String>,
        Option<String>,
        (
            String,
            String,
            String,
            String,
            String,
            String,
            Option<String>,
        ),
    ) = tx
        .query_row(
            "SELECT profile_id, profile_revision, adapter_kind, destination_id, budget_scope,
                    connection_id, requested_model, account_status, account_fingerprint,
                    controls_json, resolved_json, provider_request_id,
                    reservation_id, meter_unit, reservation_status, measurement_status,
                    period_key, reserved_json, actual_json
             FROM wf_steps WHERE run_id = ?1 AND step = ?2",
            params![run_id, step.as_str()],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                    r.get(8)?,
                    r.get(9)?,
                    r.get(10)?,
                    r.get(11)?,
                    (
                        r.get(12)?,
                        r.get(13)?,
                        r.get(14)?,
                        r.get(15)?,
                        r.get(16)?,
                        r.get(17)?,
                        r.get(18)?,
                    ),
                ))
            },
        )
        .map_err(|e| internal("load step for receipt", e))?;
    let adapter_kind =
        AdapterKind::parse(&row.2).ok_or_else(|| RunError::Internal("corrupt adapter".into()))?;
    let resolved: ResolvedIdentity = match &row.10 {
        Some(json) => serde_json::from_str(json).map_err(|e| internal("decode resolved", e))?,
        None => ResolvedIdentity::from_evidence(adapter_kind, &row.3, None, None, None, None),
    };
    let controls: ReceiptControls =
        serde_json::from_str(&row.9).map_err(|e| internal("decode controls", e))?;
    let u = &row.12;
    let usage = UsageReceipt {
        reservation_id: Uuid::parse_str(&u.0).map_err(|e| internal("decode reservation", e))?,
        budget_scope: row.4.clone(),
        meter_unit: MeterUnit::parse(&u.1)
            .ok_or_else(|| RunError::Internal("corrupt meter".into()))?,
        status: UsageStatus::parse(&u.2)
            .ok_or_else(|| RunError::Internal("corrupt usage status".into()))?,
        measurement_status: MeasurementStatus::parse(&u.3)
            .ok_or_else(|| RunError::Internal("corrupt measurement".into()))?,
        period_key: u.4.clone(),
        reserved: parse_usage_amounts(&u.5)?,
        actual: u.6.as_deref().map(parse_usage_amounts).transpose()?,
    };
    let mut stmt = tx
        .prepare(
            "SELECT source_id, ref_id, sha256 FROM run_evidence
             WHERE run_id = ?1 AND profile_id = ?2 AND kind = 'source_snapshot'
             ORDER BY COALESCE(source_order, 9999) ASC, ref_id ASC",
        )
        .map_err(|e| internal("prepare step inputs", e))?;
    let pinned_inputs = stmt
        .query_map(params![run_id, profile_str], |r| {
            Ok((
                r.get::<_, Option<String>>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })
        .map_err(|e| internal("query step inputs", e))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| internal("collect step inputs", e))?
        .into_iter()
        .map(|(source_id, ref_id, sha256)| {
            Ok(PinnedInput {
                source_id: source_id.unwrap_or_default(),
                ref_id: Uuid::parse_str(&ref_id).map_err(|e| internal("decode ref", e))?,
                sha256,
            })
        })
        .collect::<Result<Vec<_>, RunError>>()?;
    Ok(ExecutionReceipt {
        profile_id: row.0,
        profile_revision: row.1,
        budget_scope: row.4,
        account_identity: AccountIdentity {
            status: if row.7 == "verified" {
                AccountStatus::Verified
            } else {
                AccountStatus::Unknown
            },
            fingerprint: row.8,
        },
        requested: RequestedIdentity {
            adapter_kind,
            destination_id: row.3,
            connection_id: row.5,
            model: row.6,
        },
        resolved,
        pinned_inputs,
        controls,
        usage,
        provider_request_id: row.11.filter(|s| !s.is_empty()),
    })
}

/// Settles one step's reservation exactly once, from its durable dispatch evidence.
fn settle_step_usage_in_tx(
    tx: &rusqlite::Transaction<'_>,
    run_id: &str,
    step: &str,
) -> Result<(), RunError> {
    #[allow(clippy::type_complexity)]
    let row: Option<(String, String, Option<String>, String, Option<String>)> = tx
        .query_row(
            "SELECT meter_unit, reserved_json, may_dispatch_at, effect_state, observation_json
             FROM wf_steps WHERE run_id = ?1 AND step = ?2 AND reservation_status = 'reserved'",
            params![run_id, step],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()
        .map_err(|e| internal("load step reservation", e))?;
    let Some((meter, reserved, marker, effect, observation)) = row else {
        return Ok(());
    };
    let meter =
        MeterUnit::parse(&meter).ok_or_else(|| RunError::Internal("corrupt meter".into()))?;
    let reserved = parse_usage_amounts(&reserved)?;
    let observation: Option<UsageObservation> = observation
        .as_deref()
        .map(serde_json::from_str)
        .transpose()
        .map_err(|e| internal("decode step observation", e))?;
    let evidence = if marker.is_some() {
        DispatchEvidence::Dispatched
    } else {
        DispatchEvidence::NeverDispatched
    };
    let settled = settle_usage(meter, &reserved, observation.as_ref(), evidence);
    let actual = settled
        .actual
        .as_ref()
        .map(serde_json::to_string)
        .transpose()
        .map_err(|e| internal("encode actual usage", e))?;
    tx.execute(
        "UPDATE wf_steps SET reservation_status = ?1, measurement_status = ?2, actual_json = ?3,
             charge_tokens = ?4, charge_cost_micros = ?5, charge_requests = ?6, slot_held = ?7
         WHERE run_id = ?8 AND step = ?9 AND reservation_status = 'reserved'",
        params![
            settled.status.as_str(),
            settled.measurement.as_str(),
            actual,
            settled.charge.total_tokens.unwrap_or(0),
            settled.charge.cost_micros_usd.unwrap_or(0),
            settled.charge.requests.unwrap_or(0),
            (effect == "unresolved") as i64,
            run_id,
            step,
        ],
    )
    .map_err(|e| internal("settle step reservation", e))?;
    Ok(())
}

/// Seals a dispatched step: settles its usage, then stores its immutable receipt and digest.
fn seal_step_in_tx(
    tx: &rusqlite::Transaction<'_>,
    profile_str: &str,
    run_id: &str,
    step: StepName,
) -> Result<(), RunError> {
    settle_step_usage_in_tx(tx, run_id, step.as_str())?;
    let receipt = build_step_receipt_in_tx(tx, profile_str, run_id, step)?;
    let value = serde_json::to_value(&receipt).map_err(|e| internal("encode receipt", e))?;
    let bytes = canonical_json(&value);
    tx.execute(
        "UPDATE wf_steps SET receipt_json = ?1, receipt_sha256 = ?2
         WHERE run_id = ?3 AND step = ?4 AND receipt_json IS NULL",
        params![
            String::from_utf8_lossy(&bytes),
            sha256_hex(&bytes),
            run_id,
            step.as_str()
        ],
    )
    .map_err(|e| internal("store step receipt", e))?;
    Ok(())
}

/// Settles the steps of every terminal reviewed report run inside the committing transaction:
/// a step that never started is `skipped` (or `cancelled` with its run), a step still
/// `running` ends `failed` (or `cancelled`), and every open reservation settles once.
pub(crate) fn sweep_terminal_steps(tx: &rusqlite::Transaction<'_>) -> Result<(), RunError> {
    let rows: Vec<(String, String, String, String, String)> = {
        let mut stmt = tx
            .prepare(
                "SELECT s.run_id, s.step, s.state, ru.state, ru.profile_id
                 FROM wf_steps s JOIN runs ru ON ru.run_id = s.run_id
                 WHERE (s.state IN ('pending', 'running') OR s.reservation_status = 'reserved')
                   AND ru.state IN ('succeeded', 'failed', 'cancelled', 'interrupted')",
            )
            .map_err(|e| internal("prepare step sweep", e))?;
        let rows = stmt
            .query_map([], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })
            .map_err(|e| internal("query step sweep", e))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| internal("collect step sweep", e))?
    };
    for (run_id, step, state, run_state, profile_str) in rows {
        let cancelled = run_state == "cancelled";
        let next = match state.as_str() {
            "pending" if cancelled => Some("cancelled"),
            "pending" => Some("skipped"),
            "running" if cancelled => Some("cancelled"),
            "running" => Some("failed"),
            _ => None,
        };
        if let Some(next) = next {
            tx.execute(
                "UPDATE wf_steps SET state = ?1 WHERE run_id = ?2 AND step = ?3",
                params![next, &run_id, &step],
            )
            .map_err(|e| internal("settle step state", e))?;
        }
        let dispatched: bool = tx
            .query_row(
                "SELECT may_dispatch_at IS NOT NULL FROM wf_steps WHERE run_id = ?1 AND step = ?2",
                params![&run_id, &step],
                |r| r.get(0),
            )
            .map_err(|e| internal("read step marker", e))?;
        let name = StepName::parse(&step).ok_or_else(|| internal("corrupt step", &step))?;
        if dispatched {
            seal_step_in_tx(tx, &profile_str, &run_id, name)?;
        } else {
            settle_step_usage_in_tx(tx, &run_id, &step)?;
        }
    }
    Ok(())
}

/// Why the pre-dispatch check of one step refused it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepDenial {
    Stop,
    GrantRevoked,
    DestinationNotApproved,
    ReadinessStale,
    UsageCapReached,
    /// The run is no longer active or the step cannot start (already settled).
    Inactive,
}

impl StepDenial {
    pub fn terminal(self) -> (RunState, &'static str) {
        match self {
            Self::Stop | Self::Inactive => (RunState::Cancelled, "stop_requested"),
            Self::GrantRevoked => (RunState::Failed, "grant_revoked"),
            Self::DestinationNotApproved => (RunState::Failed, "destination_not_approved"),
            Self::ReadinessStale => (RunState::Failed, "readiness_stale"),
            Self::UsageCapReached => (RunState::Failed, "usage_cap_reached"),
        }
    }
}

/// Result of a step's adapter call, recorded by [`StateStore::wf_finish_step`].
pub struct StepFinish<'a> {
    pub state: StepState,
    pub output_sha256: Option<&'a str>,
    pub usage: Option<&'a UsageObservation>,
    pub resolved: Option<&'a ResolvedIdentity>,
    pub provider_request_id: Option<&'a str>,
    /// Teardown could not prove absence: the slot stays held.
    pub effect_unresolved: bool,
}

/// Publication facts for the single profile transaction (contract section 7).
pub struct WfPublication<'a> {
    pub run_id: Uuid,
    pub revision: RevisionRef,
    pub evidence: &'a [DocumentEvidenceRef],
    pub derived_from: Vec<Uuid>,
    pub checks: Vec<Check>,
    pub run_evidence: Vec<EvidenceRef>,
    pub now: String,
    /// The retained copy of the rendered report under `artifacts/`, served as the outcome's
    /// `report` artifact independently of the workspace.
    pub artifact_rel_path: String,
    pub artifact_len: i64,
}

fn authority_in_tx(
    tx: &rusqlite::Transaction<'_>,
    profile_str: &str,
    run_id: &str,
    project_id: &str,
    steps: &[&WfStepRow],
) -> Result<Option<StepDenial>, RunError> {
    let snap = read_snapshot_in_tx(tx, profile_str, run_id)?;
    if snap.state.is_terminal() {
        return Ok(Some(StepDenial::Inactive));
    }
    let cancel: i64 = tx
        .query_row(
            "SELECT cancel_requested FROM runs WHERE run_id = ?1",
            params![run_id],
            |r| r.get(0),
        )
        .map_err(|e| internal("read cancel flag", e))?;
    if cancel != 0 {
        return Ok(Some(StepDenial::Stop));
    }
    if !check_task_grants_active_in_tx(tx, profile_str, &snap.task_id)? {
        return Ok(Some(StepDenial::GrantRevoked));
    }
    for step in steps {
        if approved_revision_in_tx(tx, project_id, &step.destination_id)?
            != Some(step.approved_revision)
        {
            return Ok(Some(StepDenial::DestinationNotApproved));
        }
    }
    Ok(None)
}

impl StateStore {
    fn wf_profile(&self) -> String {
        self.inner.profile_id.to_string()
    }

    /// Stop, a revoked grant or a destination no longer approved at its pinned revision.
    pub fn wf_authority_loss(&self, run_id: Uuid) -> Option<StepDenial> {
        if self.is_closed() {
            return Some(StepDenial::Stop);
        }
        let run = run_id.to_string();
        let profile = self.wf_profile();
        self.exec_read(|tx| {
            let Some(ctx) = load_context_in_tx(tx, &run)? else {
                return Ok(Some(StepDenial::Inactive));
            };
            authority_in_tx(
                tx,
                &profile,
                &run,
                &ctx.project_id,
                &[&ctx.write, &ctx.review],
            )
        })
        .unwrap_or(Some(StepDenial::Stop))
    }

    /// The durable context of a reviewed report run, or `None` for any other run.
    pub fn wf_context(&self, run_id: Uuid) -> Result<Option<WfContext>, RunError> {
        let run = run_id.to_string();
        self.exec_read(|tx| load_context_in_tx(tx, &run))
    }

    /// The 1.1 `workflow` projection of a run, or `None` for a comparison run.
    pub fn wf_projection(&self, run_id: Uuid) -> Result<Option<ReviewedReportRun>, RunError> {
        let run = run_id.to_string();
        self.exec_read(|tx| projection_in_tx(tx, &run))
    }

    /// `GET /v1/runs/{run_id}/steps/{step}`: the step's immutable `ExecutionReceipt`. `None`
    /// before the step is dispatched or for a skipped step. A running step reads its current
    /// receipt facts.
    pub fn wf_step_receipt(
        &self,
        caller: apollo_core::admission::CallerContext,
        run_id: Uuid,
        step: StepName,
    ) -> Result<Option<serde_json::Value>, RunError> {
        apollo_core::admission::check_caller_history_access(&caller, self.inner.profile_id)?;
        let run = run_id.to_string();
        let profile = self.wf_profile();
        self.exec_read(|tx| {
            read_snapshot_in_tx(tx, &profile, &run)?;
            if let Some(json) = step_receipt_json_in_tx(tx, &run, step)? {
                return serde_json::from_str(&json)
                    .map(Some)
                    .map_err(|e| internal("decode step receipt", e));
            }
            let dispatched: Option<bool> = tx
                .query_row(
                    "SELECT may_dispatch_at IS NOT NULL FROM wf_steps WHERE run_id = ?1 AND step = ?2",
                    params![&run, step.as_str()],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|e| internal("read step marker", e))?;
            if dispatched != Some(true) {
                return Ok(None);
            }
            let receipt = build_step_receipt_in_tx(tx, &profile, &run, step)?;
            serde_json::to_value(receipt)
                .map(Some)
                .map_err(|e| internal("encode receipt", e))
        })
    }

    /// Commits one step's durable `may_dispatch` marker after rechecking Stop, grants, every
    /// pinned destination at its approved revision, readiness and (for the review step) the
    /// spend bound with the Writer's charged amount. A denial commits nothing.
    pub fn wf_begin_step(
        &self,
        run_id: Uuid,
        step: StepName,
        input_sha256: &str,
    ) -> Result<Result<StepBinding, StepDenial>, RunError> {
        let run = run_id.to_string();
        let profile = self.wf_profile();
        let now = self.clock_now();
        self.exec_write(|tx| {
            let ctx = load_context_in_tx(tx, &run)?
                .ok_or_else(|| RunError::NotFound("workflow run".into()))?;
            let row = match step {
                StepName::Write => &ctx.write,
                StepName::Review => &ctx.review,
            };
            if row.state != StepState::Pending || row.dispatched {
                return Ok(Err(StepDenial::Inactive));
            }
            if let Some(denial) = authority_in_tx(
                tx,
                &profile,
                &run,
                &ctx.project_id,
                &[&ctx.write, &ctx.review],
            )? {
                return Ok(Err(denial));
            }
            let readiness = load_readiness_in_tx(tx, &row.profile_id)?;
            let Some(readiness) = readiness.filter(|r| {
                readiness_is_fresh(r, now) && r.fingerprint == row.readiness_fingerprint
            }) else {
                return Ok(Err(StepDenial::ReadinessStale));
            };
            let Some(pinned_profile) =
                load_profile_in_tx(tx, &row.profile_id, Some(row.profile_revision))?
            else {
                return Ok(Err(StepDenial::ReadinessStale));
            };
            let binding = StepBinding {
                profile: pinned_profile,
                readiness_fingerprint: row.readiness_fingerprint.clone(),
                adapter_version: readiness.observation.adapter_version.clone(),
            };
            if step == StepName::Review {
                if ctx.write.state != StepState::Succeeded {
                    return Ok(Err(StepDenial::Inactive));
                }
                let charged: (i64, i64, String) = tx
                    .query_row(
                        "SELECT charge_tokens, charge_cost_micros, meter_unit FROM wf_steps
                         WHERE run_id = ?1 AND step = 'write'",
                        params![&run],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .map_err(|e| internal("read writer charge", e))?;
                let reserved: String = tx
                    .query_row(
                        "SELECT reserved_json FROM wf_steps WHERE run_id = ?1 AND step = 'review'",
                        params![&run],
                        |r| r.get(0),
                    )
                    .map_err(|e| internal("read reviewer reservation", e))?;
                let writer = UsageAmounts {
                    total_tokens: Some(charged.0),
                    cost_micros_usd: Some(charged.1),
                    ..UsageAmounts::default()
                };
                let _ = charged.2;
                if check_spend_bound(&ctx.selection, &[writer, parse_usage_amounts(&reserved)?])
                    .is_err()
                {
                    return Ok(Err(StepDenial::UsageCapReached));
                }
            }
            tx.execute(
                "UPDATE wf_steps SET may_dispatch_at = ?1, effect_state = 'dispatched',
                     state = 'running', input_sha256 = ?2
                 WHERE run_id = ?3 AND step = ?4 AND may_dispatch_at IS NULL",
                params![rfc3339(now), input_sha256, &run, step.as_str()],
            )
            .map_err(|e| internal("commit step marker", e))?;
            Ok(Ok(binding))
        })
    }

    /// Records a step's result and seals its receipt. Late output after the run settled is
    /// still recorded as evidence of the effect, but never changes the run.
    pub fn wf_finish_step(
        &self,
        run_id: Uuid,
        step: StepName,
        finish: &StepFinish<'_>,
    ) -> Result<(), RunError> {
        let run = run_id.to_string();
        let profile = self.wf_profile();
        let usage = finish
            .usage
            .map(serde_json::to_string)
            .transpose()
            .map_err(|e| internal("encode step usage", e))?;
        let resolved = finish
            .resolved
            .map(serde_json::to_string)
            .transpose()
            .map_err(|e| internal("encode resolved", e))?;
        self.exec_write(|tx| {
            tx.execute(
                "UPDATE wf_steps SET state = CASE WHEN state = 'running' THEN ?1 ELSE state END,
                     output_sha256 = COALESCE(output_sha256, ?2),
                     observation_json = COALESCE(observation_json, ?3),
                     resolved_json = COALESCE(resolved_json, ?4),
                     provider_request_id = COALESCE(provider_request_id, ?5),
                     effect_state = ?6
                 WHERE run_id = ?7 AND step = ?8 AND may_dispatch_at IS NOT NULL",
                params![
                    finish.state.as_str(),
                    finish.output_sha256,
                    usage,
                    resolved,
                    finish.provider_request_id,
                    if finish.effect_unresolved {
                        "unresolved"
                    } else {
                        "resolved"
                    },
                    &run,
                    step.as_str(),
                ],
            )
            .map_err(|e| internal("record step result", e))?;
            seal_step_in_tx(tx, &profile, &run, step)
        })
    }

    /// Stores the Writer's draft and its rendered bytes.
    pub fn wf_record_draft(
        &self,
        run_id: Uuid,
        draft: &WriterDraft,
        rendered: &[u8],
    ) -> Result<(), RunError> {
        let run = run_id.to_string();
        let json = serde_json::to_string(draft).map_err(|e| internal("encode draft", e))?;
        self.exec_write(|tx| {
            tx.execute(
                "UPDATE wf_runs SET draft_json = ?1, draft_bytes = ?2 WHERE run_id = ?3",
                params![&json, rendered, &run],
            )
            .map_err(|e| internal("record draft", e))?;
            Ok(())
        })
    }

    /// Stores the check records and, once the Reviewer returned, its verdict and evidence ref.
    pub fn wf_record_checks(
        &self,
        run_id: Uuid,
        checks: &[Check],
        verdict: Option<(&ReviewVerdict, Uuid)>,
    ) -> Result<(), RunError> {
        let run = run_id.to_string();
        let checks = serde_json::to_string(checks).map_err(|e| internal("encode checks", e))?;
        let verdict = verdict
            .map(|(v, r)| serde_json::to_string(v).map(|json| (json, r.to_string())))
            .transpose()
            .map_err(|e| internal("encode verdict", e))?;
        self.exec_write(|tx| {
            tx.execute(
                "UPDATE wf_runs SET checks_json = ?1 WHERE run_id = ?2",
                params![&checks, &run],
            )
            .map_err(|e| internal("record checks", e))?;
            if let Some((json, ref_id)) = &verdict {
                tx.execute(
                    "UPDATE wf_runs SET verdict_json = ?1, verdict_ref_id = ?2 WHERE run_id = ?3",
                    params![json, ref_id, &run],
                )
                .map_err(|e| internal("record verdict", e))?;
            }
            Ok(())
        })
    }

    /// Records the retained review verdict as this run's `check_input` evidence.
    pub fn wf_record_verdict_evidence(
        &self,
        run_id: Uuid,
        ref_id: Uuid,
        sha256: &str,
        byte_len: i64,
        storage_rel_path: &str,
    ) -> Result<(), RunError> {
        let run = run_id.to_string();
        let profile = self.wf_profile();
        let now = rfc3339(self.clock_now());
        self.exec_write(|tx| {
            let project: String = tx
                .query_row(
                    "SELECT project_id FROM wf_runs WHERE run_id = ?1",
                    params![&run],
                    |r| r.get(0),
                )
                .map_err(|e| internal("read workflow project", e))?;
            tx.execute(
                "INSERT INTO run_evidence (run_id, ref_id, profile_id, project_id, source_id,
                     source_order, kind, sha256, media_type, byte_len, storage_rel_path, created_at)
                 VALUES (?1, ?2, ?3, ?4, NULL, NULL, 'check_input', ?5, 'application/json', ?6, ?7, ?8)",
                params![&run, ref_id.to_string(), &profile, &project, sha256, byte_len, storage_rel_path, &now],
            )
            .map_err(|e| internal("record verdict evidence", e))?;
            Ok(())
        })
    }
}

/// The run-side half of the publication transaction: confirms that no Stop won, that the
/// project and source grants and every pinned destination still hold, then commits the run's
/// success outcome, its terminal event and the publication receipt. The Files half (document,
/// revision 1) runs in the same transaction; an `Err` rolls both back.
pub(crate) fn commit_publication_in_tx(
    tx: &rusqlite::Transaction<'_>,
    profile_str: &str,
    p: &WfPublication<'_>,
) -> Result<Result<PublicationReceipt, StepDenial>, RunError> {
    let run = p.run_id.to_string();
    let ctx =
        load_context_in_tx(tx, &run)?.ok_or_else(|| RunError::NotFound("workflow run".into()))?;
    if let Some(denial) = authority_in_tx(
        tx,
        profile_str,
        &run,
        &ctx.project_id,
        &[&ctx.write, &ctx.review],
    )? {
        return Ok(Err(denial));
    }
    let current = read_snapshot_in_tx(tx, profile_str, &run)?;
    let receipt = PublicationReceipt {
        run_id: p.run_id,
        published: p.revision.clone(),
        evidence: p
            .evidence
            .iter()
            .map(|e| serde_json::to_value(e).map_err(|err| internal("encode evidence", err)))
            .collect::<Result<_, _>>()?,
        derived_from: p.derived_from.clone(),
        published_at: p.now.clone(),
    };
    let outcome = Outcome {
        state: TerminalOutcomeState::Succeeded,
        reason: None,
        checks: p.checks.clone(),
        report: Some(ArtifactRef {
            ref_id: p.revision.document_id,
            sha256: Some(p.revision.sha256.clone()),
            kind: Some("report".into()),
        }),
        evidence: p.run_evidence.clone(),
        reconciliation_required: false,
        extra: Default::default(),
    };
    let outcome_json =
        serde_json::to_string(&outcome).map_err(|e| internal("encode outcome", e))?;
    let next_seq = current.cursor_seq + 1;
    let event = build_event(
        p.run_id,
        next_seq,
        EventKind::Settled,
        RunState::Succeeded,
        p.now.clone(),
    );
    tx.execute(
        "UPDATE runs SET state = 'succeeded', cursor_seq = ?1, decision_json = NULL,
             outcome_json = ?2, updated_at = ?3
         WHERE run_id = ?4 AND profile_id = ?5",
        params![next_seq, &outcome_json, &p.now, &run, profile_str],
    )
    .map_err(|e| internal("update published run", e))?;
    tx.execute(
        "INSERT INTO run_artifacts (
             run_id, ref_id, profile_id, project_id, kind, sha256,
             media_type, byte_len, storage_rel_path, created_at
         )
         VALUES (?1, ?2, ?3, ?4, 'report', ?5, 'text/markdown; charset=utf-8', ?6, ?7, ?8)",
        params![
            &run,
            p.revision.document_id.to_string(),
            profile_str,
            &ctx.project_id,
            &p.revision.sha256,
            p.artifact_len,
            &p.artifact_rel_path,
            &p.now,
        ],
    )
    .map_err(|e| internal("insert report artifact", e))?;
    tx.execute(
        "INSERT INTO run_events (run_id, seq, event_type, state, occurred_at, payload_json)
         VALUES (?1, ?2, ?3, ?4, ?5, '{}')",
        params![
            &run,
            event.seq,
            &event.event_type,
            event.state.as_str(),
            &event.occurred_at
        ],
    )
    .map_err(|e| internal("insert published event", e))?;
    tx.execute(
        "UPDATE wf_runs SET published_json = ?1, publication_json = ?2, checks_json = ?3
         WHERE run_id = ?4",
        params![
            serde_json::to_string(&p.revision).map_err(|e| internal("encode revision", e))?,
            serde_json::to_string(&receipt).map_err(|e| internal("encode receipt", e))?,
            serde_json::to_string(&p.checks).map_err(|e| internal("encode checks", e))?,
            &run,
        ],
    )
    .map_err(|e| internal("record publication", e))?;
    Ok(Ok(receipt))
}

/// Revision evidence, `derived_from` source ref ids and run evidence refs.
type PublicationEvidence = (Vec<DocumentEvidenceRef>, Vec<Uuid>, Vec<EvidenceRef>);

/// The `document_revision` evidence list of the published revision: every pinned source
/// snapshot with the source grant in force, then the review verdict as `check_input`.
pub(crate) fn publication_evidence_in_tx(
    tx: &rusqlite::Transaction<'_>,
    run_id: Uuid,
    project_id: &str,
) -> Result<PublicationEvidence, RunError> {
    let run = run_id.to_string();
    let mut stmt = tx
        .prepare(
            "SELECT e.ref_id, e.sha256, e.kind, e.source_id, e.media_type, e.created_at,
                    COALESCE(s.registration_rev, 1)
             FROM run_evidence e
             LEFT JOIN fixture_sources s
               ON s.project_id = e.project_id AND s.source_id = e.source_id
              AND s.profile_id = e.profile_id
             WHERE e.run_id = ?1
             ORDER BY CASE e.kind WHEN 'source_snapshot' THEN 0 ELSE 1 END,
                      COALESCE(e.source_order, 9999), e.ref_id",
        )
        .map_err(|e| internal("prepare publication evidence", e))?;
    #[allow(clippy::type_complexity)]
    let rows: Vec<(String, String, String, Option<String>, String, String, i64)> = stmt
        .query_map(params![&run], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
            ))
        })
        .map_err(|e| internal("query publication evidence", e))?
        .collect::<Result<_, _>>()
        .map_err(|e| internal("collect publication evidence", e))?;
    let mut evidence = Vec::new();
    let mut derived = Vec::new();
    let mut refs = Vec::new();
    for (ref_id, sha256, kind, source_id, media_type, captured_at, registration_rev) in rows {
        let ref_id = Uuid::parse_str(&ref_id).map_err(|e| internal("decode evidence ref", e))?;
        refs.push(EvidenceRef {
            ref_id,
            sha256: Some(sha256.clone()),
            kind: Some(kind.clone()),
        });
        if kind == "source_snapshot" {
            derived.push(ref_id);
            evidence.push(DocumentEvidenceRef::SourceSnapshot(RunEvidence {
                ref_id,
                sha256,
                run_id,
                captured_at,
                media_type,
                grant: GrantAtCapture::ProjectSource {
                    project_id: project_id.to_string(),
                    source_id: source_id.unwrap_or_default(),
                    registration_rev: registration_rev.max(1) as u64,
                },
            }));
        } else {
            evidence.push(DocumentEvidenceRef::CheckInput(RunEvidence {
                ref_id,
                sha256,
                run_id,
                captured_at,
                media_type,
                grant: GrantAtCapture::Project {
                    project_id: project_id.to_string(),
                },
            }));
        }
    }
    Ok((evidence, derived, refs))
}

/// Restart recovery for the steps of one reviewed report run: a dispatched step that was still
/// `running` resolves its effect like an attempt (execution 3.2). Returns `true` when a local
/// step's absence is unproven, so its slot stays held and the run needs reconciliation.
pub(crate) fn recover_running_steps_in_tx(
    tx: &rusqlite::Transaction<'_>,
    run_id: &str,
    run_uuid: Uuid,
    probe: Option<&dyn crate::execution::EffectProbe>,
) -> Result<bool, RunError> {
    let rows: Vec<(String, String)> = {
        let mut stmt = tx
            .prepare(
                "SELECT step, adapter_kind FROM wf_steps
                 WHERE run_id = ?1 AND state = 'running' AND effect_state = 'dispatched'",
            )
            .map_err(|e| internal("prepare step recovery", e))?;
        let rows = stmt
            .query_map(params![run_id], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(|e| internal("query step recovery", e))?;
        rows.collect::<Result<_, _>>()
            .map_err(|e| internal("collect step recovery", e))?
    };
    let mut unresolved = false;
    for (step, kind) in rows {
        let kind = AdapterKind::parse(&kind).ok_or_else(|| internal("corrupt adapter", &kind))?;
        let resolved = kind.is_cloud() || probe.is_some_and(|p| p.confirm_absent(kind, run_uuid));
        tx.execute(
            "UPDATE wf_steps SET effect_state = ?1 WHERE run_id = ?2 AND step = ?3",
            params![
                if resolved { "resolved" } else { "unresolved" },
                run_id,
                &step
            ],
        )
        .map_err(|e| internal("update step effect", e))?;
        unresolved |= !resolved;
    }
    Ok(unresolved)
}
