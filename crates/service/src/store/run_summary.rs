//! Shared run-summary projection and paged reads for D1.0a (G1/G3).

use apollo_core::admission::{check_caller_history_access, CallerContext};
use apollo_core::runs::RunError;
use apollo_core::wire::{
    DecisionPrompt, Outcome, PendingDecisionSummary, RunProgress, RunState, RunSummary,
    RunSummaryPage, RUN_SUMMARY_GOAL_MAX_CHARS,
};
use apollo_core::workflows::{StepName, StepState};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use rusqlite::{params, params_from_iter, OptionalExtension};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{check_run_grants_active_in_tx, run_read_tx, StateStore};

pub const DEFAULT_RUN_SUMMARY_LIMIT: i64 = 20;
pub const MAX_RUN_SUMMARY_LIMIT: i64 = 100;

#[derive(Debug, Clone, Default)]
pub struct RunSummaryListFilter {
    pub states: Vec<RunState>,
    pub task_id: Option<Uuid>,
    pub pending_decisions: bool,
    pub terminal_only: bool,
    pub limit: i64,
    pub cursor: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SummaryCursor {
    u: String,
    i: String,
}

fn encode_cursor(updated_at: &str, run_id: &str) -> String {
    let raw = serde_json::to_vec(&SummaryCursor {
        u: updated_at.to_string(),
        i: run_id.to_string(),
    })
    .expect("cursor encode");
    URL_SAFE_NO_PAD.encode(raw)
}

fn decode_cursor(raw: &str) -> Result<(String, String), RunError> {
    let bytes = URL_SAFE_NO_PAD
        .decode(raw.as_bytes())
        .map_err(|_| RunError::InvalidCursor("invalid run summary cursor".into()))?;
    let parsed: SummaryCursor = serde_json::from_slice(&bytes)
        .map_err(|_| RunError::InvalidCursor("invalid run summary cursor".into()))?;
    if parsed.u.is_empty() || Uuid::parse_str(&parsed.i).is_err() {
        return Err(RunError::InvalidCursor("invalid run summary cursor".into()));
    }
    Ok((parsed.u, parsed.i))
}

fn truncate_goal(goal: &str) -> String {
    goal.chars().take(RUN_SUMMARY_GOAL_MAX_CHARS).collect()
}

#[allow(clippy::too_many_arguments)]
fn project_run_summary_in_tx(
    tx: &rusqlite::Transaction<'_>,
    profile_id: &str,
    run_id_str: &str,
    task_id_str: &str,
    attempt_number: i64,
    parent_run_id_str: Option<String>,
    state_str: &str,
    cancel_requested: i64,
    admitted_at: String,
    decision_json: Option<String>,
    outcome_json: Option<String>,
    project_id: String,
    goal: String,
    source_ids_json: String,
) -> Result<RunSummary, RunError> {
    let run_id = Uuid::parse_str(run_id_str)
        .map_err(|e| RunError::Internal(format!("corrupt run_id: {e}")))?;
    let task_id = Uuid::parse_str(task_id_str)
        .map_err(|e| RunError::Internal(format!("corrupt task_id: {e}")))?;
    let parent_run_id = parent_run_id_str
        .map(|s| Uuid::parse_str(&s))
        .transpose()
        .map_err(|e| RunError::Internal(format!("corrupt parent_run_id: {e}")))?;
    let state = RunState::parse(state_str)
        .ok_or_else(|| RunError::Internal(format!("corrupt run state: {state_str}")))?;
    let decision = decision_json
        .map(|s| serde_json::from_str::<DecisionPrompt>(&s))
        .transpose()
        .map_err(|e| RunError::Internal(format!("corrupt decision_json: {e}")))?;
    let outcome = outcome_json
        .map(|s| serde_json::from_str::<Outcome>(&s))
        .transpose()
        .map_err(|e| RunError::Internal(format!("corrupt outcome_json: {e}")))?;
    let submitted_source_ids: Vec<String> = serde_json::from_str(&source_ids_json)
        .map_err(|e| RunError::Internal(format!("corrupt source_ids_json: {e}")))?;

    let settled_at = if state.is_terminal() {
        tx.query_row(
            "SELECT occurred_at FROM run_events
             WHERE run_id = ?1 AND event_type = 'settled'
             ORDER BY seq DESC LIMIT 1",
            params![run_id_str],
            |r| r.get::<_, String>(0),
        )
        .optional()
        .map_err(|e| RunError::Internal(format!("query settled_at: {e}")))?
    } else {
        None
    };

    let authorized = check_run_grants_active_in_tx(tx, profile_id, &task_id, run_id_str)?;
    let progress = run_progress_in_tx(tx, run_id_str, state.is_terminal())?;

    let (checks, report, evidence, outcome_reason, reconciliation_required) = match &outcome {
        Some(o) => (
            o.checks.clone(),
            o.report.clone(),
            o.evidence.clone(),
            o.reason.clone(),
            o.reconciliation_required,
        ),
        None => (Vec::new(), None, Vec::new(), None, false),
    };

    let pending_decision = if authorized && state == RunState::WaitingForInput {
        decision.map(|d| PendingDecisionSummary {
            decision_id: d.decision_id,
            kind: d.kind,
            option_ids: d.option_ids,
            expires_at: d.expires_at,
        })
    } else {
        None
    };

    let (goal_out, project_out, sources_out) = if authorized {
        (
            Some(truncate_goal(&goal)),
            Some(project_id),
            Some(submitted_source_ids),
        )
    } else {
        (None, None, None)
    };

    Ok(RunSummary {
        run_id,
        task_id,
        attempt_number,
        parent_run_id,
        state,
        cancel_requested: cancel_requested != 0,
        reconciliation_required,
        admitted_at,
        settled_at,
        outcome_reason,
        checks,
        report,
        evidence,
        goal: goal_out,
        project_id: project_out,
        submitted_source_ids: sources_out,
        pending_decision,
        progress,
        extra: Default::default(),
    })
}

/// api-cli "Run progress": the running step, else the next pending step of a live run, else the
/// last step dispatched (its marker committed). Runs without workflow steps have none.
fn run_progress_in_tx(
    tx: &rusqlite::Transaction<'_>,
    run_id: &str,
    terminal: bool,
) -> Result<Option<RunProgress>, RunError> {
    let mut stmt = tx
        .prepare_cached(
            "SELECT step, state, profile_id, may_dispatch_at IS NOT NULL FROM wf_steps WHERE run_id = ?1
             ORDER BY CASE step WHEN 'write' THEN 0 ELSE 1 END",
        )
        .map_err(|e| RunError::Internal(format!("prepare run progress: {e}")))?;
    let rows = stmt
        .query_map(params![run_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, bool>(3)?,
            ))
        })
        .map_err(|e| RunError::Internal(format!("query run progress: {e}")))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| RunError::Internal(format!("collect run progress: {e}")))?;
    let mut steps = Vec::with_capacity(rows.len());
    for (step, state, profile, dispatched) in rows {
        let step = StepName::parse(&step)
            .ok_or_else(|| RunError::Internal(format!("corrupt step: {step}")))?;
        let state = StepState::parse(&state)
            .ok_or_else(|| RunError::Internal(format!("corrupt step state: {state}")))?;
        steps.push((step, state, profile, dispatched));
    }
    let pick = steps
        .iter()
        .find(|s| s.1 == StepState::Running)
        .or_else(|| {
            (!terminal)
                .then(|| steps.iter().find(|s| s.1 == StepState::Pending))
                .flatten()
        })
        .or_else(|| steps.iter().rev().find(|s| s.3));
    Ok(pick.map(|(step, state, profile, _)| RunProgress {
        step: *step,
        state: *state,
        profile_id: profile.clone(),
        extra: Default::default(),
    }))
}

type SummaryRow = (
    String,
    String,
    i64,
    Option<String>,
    String,
    i64,
    String,
    Option<String>,
    Option<String>,
    String,
    String,
    String,
    String,
);

fn build_summary_list_sql(
    filter: &RunSummaryListFilter,
    cursor: Option<&(String, String)>,
    pending_waiting_prefilter: bool,
    row_limit: i64,
) -> (String, Vec<String>) {
    let mut where_extra = String::new();
    let mut bind: Vec<String> = Vec::new();

    if !filter.states.is_empty() {
        let marks = (0..filter.states.len())
            .map(|_| "?")
            .collect::<Vec<_>>()
            .join(", ");
        where_extra.push_str(&format!(" AND r.state IN ({marks})"));
        for s in &filter.states {
            bind.push(s.as_str().to_string());
        }
    }
    if filter.terminal_only {
        where_extra.push_str(" AND r.state IN ('succeeded', 'failed', 'cancelled', 'interrupted')");
    }
    if pending_waiting_prefilter {
        where_extra.push_str(" AND r.state = 'waiting_for_input' AND r.decision_json IS NOT NULL");
    }
    if let Some(task_id) = filter.task_id {
        where_extra.push_str(" AND r.task_id = ?");
        bind.push(task_id.to_string());
    }
    if let Some((cu, ci)) = cursor {
        where_extra.push_str(" AND (r.updated_at < ? OR (r.updated_at = ? AND r.run_id < ?))");
        bind.push(cu.clone());
        bind.push(cu.clone());
        bind.push(ci.clone());
    }

    bind.push(row_limit.to_string());

    let sql = format!(
        "SELECT r.run_id, r.task_id, r.attempt_number, r.parent_run_id, r.state,
                r.cancel_requested, r.created_at, r.decision_json, r.outcome_json,
                t.project_id, t.goal, t.source_ids_json, r.updated_at
         FROM runs r
         JOIN tasks t ON t.task_id = r.task_id
         WHERE r.profile_id = ?{where_extra}
         ORDER BY r.updated_at DESC, r.run_id DESC
         LIMIT ?"
    );
    (sql, bind)
}

fn fetch_summary_rows(
    tx: &rusqlite::Transaction<'_>,
    profile_str: &str,
    filter: &RunSummaryListFilter,
    cursor: Option<&(String, String)>,
    row_limit: i64,
    pending_waiting_prefilter: bool,
) -> Result<Vec<SummaryRow>, RunError> {
    let (sql, mut bind) =
        build_summary_list_sql(filter, cursor, pending_waiting_prefilter, row_limit);
    let mut params: Vec<String> = vec![profile_str.to_string()];
    params.append(&mut bind);

    let mut stmt = tx
        .prepare(&sql)
        .map_err(|e| RunError::Internal(format!("prepare run summaries: {e}")))?;
    let param_refs: Vec<&dyn rusqlite::ToSql> =
        params.iter().map(|v| v as &dyn rusqlite::ToSql).collect();
    let rows = stmt
        .query_map(params_from_iter(param_refs.iter().copied()), |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, i64>(5)?,
                r.get::<_, String>(6)?,
                r.get::<_, Option<String>>(7)?,
                r.get::<_, Option<String>>(8)?,
                r.get::<_, String>(9)?,
                r.get::<_, String>(10)?,
                r.get::<_, String>(11)?,
                r.get::<_, String>(12)?,
            ))
        })
        .map_err(|e| RunError::Internal(format!("query run summaries: {e}")))?;

    let mut collected = Vec::new();
    for item in rows {
        collected.push(item.map_err(|e| RunError::Internal(format!("read summary row: {e}")))?);
    }
    Ok(collected)
}

fn project_summary_row(
    tx: &rusqlite::Transaction<'_>,
    profile_str: &str,
    row: &SummaryRow,
) -> Result<RunSummary, RunError> {
    let (
        run_id_val,
        task_id_str,
        attempt_number,
        parent_run_id_str,
        state_str,
        cancel_requested,
        admitted_at,
        decision_json,
        outcome_json,
        project_id,
        goal,
        source_ids_json,
        _updated_at,
    ) = row;
    project_run_summary_in_tx(
        tx,
        profile_str,
        run_id_val,
        task_id_str,
        *attempt_number,
        parent_run_id_str.clone(),
        state_str,
        *cancel_requested,
        admitted_at.clone(),
        decision_json.clone(),
        outcome_json.clone(),
        project_id.clone(),
        goal.clone(),
        source_ids_json.clone(),
    )
}

fn list_pending_decision_summaries_page(
    tx: &rusqlite::Transaction<'_>,
    profile_str: &str,
    filter: &RunSummaryListFilter,
    cursor: Option<(String, String)>,
) -> Result<RunSummaryPage, RunError> {
    let batch_size = filter
        .limit
        .saturating_mul(4)
        .max(filter.limit + 1)
        .min(256);
    let mut scan_cursor = cursor;
    let mut eligible: Vec<(RunSummary, String)> = Vec::new();
    while (eligible.len() as i64) <= filter.limit {
        let rows = fetch_summary_rows(
            tx,
            profile_str,
            filter,
            scan_cursor.as_ref(),
            batch_size,
            true,
        )?;
        if rows.is_empty() {
            break;
        }
        let batch_len = rows.len();
        for row in rows {
            let updated_at = row.12.clone();
            let run_id_val = row.0.clone();
            scan_cursor = Some((updated_at.clone(), run_id_val));
            let summary = project_summary_row(tx, profile_str, &row)?;
            if summary.pending_decision.is_some() {
                eligible.push((summary, updated_at));
                if eligible.len() as i64 > filter.limit {
                    break;
                }
            }
        }
        if batch_len < batch_size as usize {
            break;
        }
    }

    let has_more = eligible.len() as i64 > filter.limit;
    if has_more {
        eligible.truncate(filter.limit as usize);
    }
    let next_cursor = eligible
        .last()
        .map(|(summary, updated_at)| encode_cursor(updated_at, &summary.run_id.to_string()));
    let items = eligible.into_iter().map(|(s, _)| s).collect();
    Ok(RunSummaryPage {
        items,
        next_cursor: if has_more { next_cursor } else { None },
        has_more,
        extra: Default::default(),
    })
}

fn list_run_summaries_standard_page(
    tx: &rusqlite::Transaction<'_>,
    profile_str: &str,
    filter: &RunSummaryListFilter,
    cursor: Option<(String, String)>,
) -> Result<RunSummaryPage, RunError> {
    let limit_plus = filter.limit + 1;
    let collected =
        fetch_summary_rows(tx, profile_str, filter, cursor.as_ref(), limit_plus, false)?;

    let has_more = collected.len() as i64 > filter.limit;
    let mut rows = collected;
    if has_more {
        rows.truncate(filter.limit as usize);
    }

    let mut items = Vec::with_capacity(rows.len());
    let mut last_cursor = None;
    for row in rows {
        let updated_at = row.12.clone();
        let run_id_val = row.0.clone();
        let summary = project_summary_row(tx, profile_str, &row)?;
        last_cursor = Some(encode_cursor(&updated_at, &run_id_val));
        items.push(summary);
    }

    Ok(RunSummaryPage {
        items,
        next_cursor: if has_more { last_cursor } else { None },
        has_more,
        extra: Default::default(),
    })
}

impl StateStore {
    /// Exact run-summary lookup using the shared projection.
    pub fn get_run_summary(
        &self,
        caller: CallerContext,
        run_id: Uuid,
    ) -> Result<RunSummary, RunError> {
        check_caller_history_access(&caller, self.inner.profile_id)?;
        if self.inner.closed.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(RunError::ServiceDraining);
        }
        let mut guard = self
            .inner
            .conn
            .lock()
            .map_err(|_| RunError::Internal("state store mutex poisoned".into()))?;
        if self.inner.closed.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(RunError::ServiceDraining);
        }
        let conn = guard.as_mut().ok_or(RunError::ServiceDraining)?;
        let profile_str = self.inner.profile_id.to_string();
        let run_id_str = run_id.to_string();

        run_read_tx(conn, &self.inner.closed, |tx| {
            #[allow(clippy::type_complexity)]
            let row: Option<(
                String,
                String,
                i64,
                Option<String>,
                String,
                i64,
                String,
                Option<String>,
                Option<String>,
                String,
                String,
                String,
            )> = tx
                .query_row(
                    "SELECT r.run_id, r.task_id, r.attempt_number, r.parent_run_id, r.state,
                            r.cancel_requested, r.created_at, r.decision_json, r.outcome_json,
                            t.project_id, t.goal, t.source_ids_json
                     FROM runs r
                     JOIN tasks t ON t.task_id = r.task_id
                     WHERE r.run_id = ?1 AND r.profile_id = ?2",
                    params![&run_id_str, &profile_str],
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
                        ))
                    },
                )
                .optional()
                .map_err(|e| RunError::Internal(format!("query run summary: {e}")))?;

            let Some((
                run_id_val,
                task_id_str,
                attempt_number,
                parent_run_id_str,
                state_str,
                cancel_requested,
                admitted_at,
                decision_json,
                outcome_json,
                project_id,
                goal,
                source_ids_json,
            )) = row
            else {
                return Err(RunError::NotFound(format!("run not found: {run_id}")));
            };

            project_run_summary_in_tx(
                tx,
                &profile_str,
                &run_id_val,
                &task_id_str,
                attempt_number,
                parent_run_id_str,
                &state_str,
                cancel_requested,
                admitted_at,
                decision_json,
                outcome_json,
                project_id,
                goal,
                source_ids_json,
            )
        })
    }

    /// Bounded paged run-summary list using the shared projection.
    pub fn list_run_summaries(
        &self,
        caller: CallerContext,
        filter: RunSummaryListFilter,
    ) -> Result<RunSummaryPage, RunError> {
        check_caller_history_access(&caller, self.inner.profile_id)?;
        if !(1..=MAX_RUN_SUMMARY_LIMIT).contains(&filter.limit) {
            return Err(RunError::InvalidRequest(format!(
                "limit must be between 1 and {MAX_RUN_SUMMARY_LIMIT}"
            )));
        }
        if self.inner.closed.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(RunError::ServiceDraining);
        }
        let mut guard = self
            .inner
            .conn
            .lock()
            .map_err(|_| RunError::Internal("state store mutex poisoned".into()))?;
        if self.inner.closed.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(RunError::ServiceDraining);
        }
        let conn = guard.as_mut().ok_or(RunError::ServiceDraining)?;
        let profile_str = self.inner.profile_id.to_string();
        let cursor = match &filter.cursor {
            Some(raw) => Some(decode_cursor(raw)?),
            None => None,
        };

        run_read_tx(conn, &self.inner.closed, |tx| {
            if filter.pending_decisions {
                list_pending_decision_summaries_page(tx, &profile_str, &filter, cursor.clone())
            } else {
                list_run_summaries_standard_page(tx, &profile_str, &filter, cursor.clone())
            }
        })
    }
}
