use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::{bail, Context, Result};
use apollo_core::admission::{
    authorize_new_submission, check_caller_history_access, check_replay_equivalence,
    initial_admitted_event, AdmissionError, CallerContext, GrantStatus, IdempotencyKey,
    LogicalCommand, SemanticSubmitPayload,
};
use apollo_core::comparison::ValidatedDecisionResponse;
use apollo_core::provisioning::{
    ProvisioningCommand, ProvisioningError, SemanticRegisterProjectPayload,
    SemanticRegisterSourcePayload,
};
use apollo_core::runs::{
    build_event, check_retry_replay_equivalence, classify_restart_run, evaluate_stop,
    validate_cursor, validate_retry_target, validate_state_transition, EventKind, JournalPhase,
    JournalRecord, RecoveryAction, RunError, SemanticRetryPayload, StopAction,
};
use apollo_core::sources::{SourceResolutionError, WindowsFileIdentity};
use apollo_core::wire::{
    Admission, ArtifactRef, Check, DecisionPrompt, DecisionReceipt, Event, EvidenceRef,
    GrantRevocation, Outcome, ProjectList, ProjectRecord, ProjectRegistration, RunState, Snapshot,
    SourceList, SourceRecord, SourceRegistration, TerminalOutcomeState,
};
use apollo_core::DB_SCHEMA_VERSION;
use chrono::{DateTime, Duration as ChronoDuration, SecondsFormat, Utc};
use rusqlite::{params, Connection, InterruptHandle, OptionalExtension, TransactionBehavior};
use std::path::{Path, PathBuf};
use tokio::sync::Notify;
use uuid::Uuid;

use apollo_core::execution::ExecutionError;

pub mod exec;
pub mod run_summary;

pub use run_summary::{RunSummaryListFilter, DEFAULT_RUN_SUMMARY_LIMIT, MAX_RUN_SUMMARY_LIMIT};

use crate::runtime::{Clock, SystemClock};
use crate::sources::{
    attest_owned_artifact, target_artifact_is_proven_absent, validate_scope_root_for_registration,
    validate_scoped_markdown_for_registration, AttestedArtifact,
};

#[derive(Debug, Clone)]
pub struct StoredBlobRecord {
    pub run_id: Uuid,
    pub ref_id: Uuid,
    pub sha256: String,
    pub media_type: String,
    pub storage_rel_path: String,
}

#[derive(Debug, Clone)]
pub struct RunExecutionContext {
    pub run_id: Uuid,
    pub task_id: Uuid,
    pub project_id: String,
    pub goal: String,
    pub submitted_source_ids: Vec<String>,
    pub state: RunState,
    pub cancel_requested: bool,
    pub selected_option_id: Option<String>,
    pub pinned_evidence: Vec<PinnedEvidenceRecord>,
}

#[derive(Debug, Clone)]
pub struct AuthorizedSourceRecord {
    pub profile_id: Uuid,
    pub project_id: String,
    pub scope_root: String,
    pub source_id: String,
    pub source_path: String,
    pub registration_rev: i64,
}

#[derive(Debug, Clone)]
pub struct PinnedEvidenceRecord {
    pub run_id: Uuid,
    pub ref_id: Uuid,
    pub profile_id: Uuid,
    pub project_id: String,
    pub source_id: Option<String>,
    pub source_order: Option<i64>,
    pub kind: String,
    pub sha256: String,
    pub media_type: String,
    pub byte_len: i64,
    pub storage_rel_path: String,
    pub file_identity: Option<WindowsFileIdentity>,
    pub created_at: String,
}

impl PinnedEvidenceRecord {
    pub fn to_evidence_ref(&self) -> EvidenceRef {
        EvidenceRef {
            ref_id: self.ref_id,
            sha256: Some(self.sha256.clone()),
            kind: Some(self.kind.clone()),
        }
    }
}

#[derive(Debug, Clone)]
pub struct PinSourceCommit {
    pub run_id: Uuid,
    pub ref_id: Uuid,
    pub project_id: String,
    pub expected_scope_root: String,
    pub source_id: String,
    pub expected_source_path: String,
    pub expected_registration_rev: i64,
    pub source_order: i64,
    pub sha256: String,
    pub media_type: String,
    pub byte_len: i64,
    pub storage_rel_path: String,
    pub file_identity: Option<WindowsFileIdentity>,
}

#[derive(Debug, Clone)]
pub struct EventBatch {
    pub run_id: Uuid,
    pub state: RunState,
    pub cursor_seq: i64,
    pub min_retained_seq: i64,
    pub events: Vec<Event>,
}

struct StoreInner {
    profile_id: Uuid,
    data_root: Option<PathBuf>,
    closed: Arc<AtomicBool>,
    conn: Mutex<Option<Connection>>,
    interrupt_handle: InterruptHandle,
    event_notify: Arc<Notify>,
    clock: Arc<dyn Clock>,
}

#[derive(Clone)]
pub struct StateStore {
    inner: Arc<StoreInner>,
}

impl StateStore {
    pub fn new(conn: Connection, profile_id: Uuid) -> Self {
        Self::new_with_clock(conn, profile_id, Arc::new(SystemClock))
    }

    pub fn new_with_clock(conn: Connection, profile_id: Uuid, clock: Arc<dyn Clock>) -> Self {
        Self::new_inner(conn, profile_id, None, clock)
    }

    pub fn new_with_root_and_clock(
        conn: Connection,
        profile_id: Uuid,
        data_root: PathBuf,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self::new_inner(conn, profile_id, Some(data_root), clock)
    }

    fn new_inner(
        conn: Connection,
        profile_id: Uuid,
        data_root: Option<PathBuf>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        // Use a short SQLite busy_timeout so contended BEGIN IMMEDIATE checks
        // `closed` promptly during shutdown while our retry loop provides the
        // full bounded wait during normal operation.
        let _ = conn.busy_timeout(std::time::Duration::from_millis(25));
        let interrupt_handle = conn.get_interrupt_handle();
        Self {
            inner: Arc::new(StoreInner {
                profile_id,
                data_root,
                closed: Arc::new(AtomicBool::new(false)),
                conn: Mutex::new(Some(conn)),
                interrupt_handle,
                event_notify: Arc::new(Notify::new()),
                clock,
            }),
        }
    }

    pub fn clock_now(&self) -> DateTime<Utc> {
        self.inner.clock.now()
    }

    /// Returns `true` if `stop` has been persisted for `run_id` or the store is closed.
    pub fn is_run_cancel_requested(&self, run_id: Uuid) -> bool {
        if self.inner.closed.load(Ordering::SeqCst) {
            return true;
        }
        let guard = match self.inner.conn.lock() {
            Ok(g) => g,
            Err(_) => return true,
        };
        let Some(conn) = guard.as_ref() else {
            return true;
        };
        let flag: Option<i64> = conn
            .query_row(
                "SELECT cancel_requested FROM runs WHERE run_id = ?1",
                params![run_id.to_string()],
                |row| row.get(0),
            )
            .ok();
        flag.unwrap_or(0) != 0
    }

    pub fn profile_id(&self) -> Uuid {
        self.inner.profile_id
    }

    pub fn is_closed(&self) -> bool {
        self.inner.closed.load(Ordering::SeqCst)
    }

    pub fn event_notify(&self) -> Arc<Notify> {
        Arc::clone(&self.inner.event_notify)
    }

    /// Marks the store closed, interrupts any in-flight SQLite busy-wait,
    /// waits for any active DB operation holding the mutex to finish, and
    /// drops the underlying SQLite `Connection` before returning.
    ///
    /// After `close()` returns, no queued or in-flight DB operation can start
    /// or commit, and all SQLite file handles are closed.
    pub fn close(&self) {
        self.inner.closed.store(true, Ordering::SeqCst);
        self.inner.event_notify.notify_waiters();
        self.inner.interrupt_handle.interrupt();
        if let Ok(mut guard) = self.inner.conn.lock() {
            let conn = guard.take();
            drop(conn);
        }
    }

    pub fn with_connection<T>(&self, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        let guard = self
            .inner
            .conn
            .lock()
            .map_err(|_| anyhow::anyhow!("state store mutex poisoned"))?;
        let conn = guard
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("state store closed"))?;
        f(conn)
    }

    pub fn admit_task(
        &self,
        caller: CallerContext,
        key: &IdempotencyKey,
        payload: &SemanticSubmitPayload,
    ) -> Result<Admission, AdmissionError> {
        check_caller_history_access(&caller, self.inner.profile_id)?;
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(AdmissionError::ServiceDraining);
        }

        let mut guard = self
            .inner
            .conn
            .lock()
            .map_err(|_| AdmissionError::Internal("state store mutex poisoned".into()))?;
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(AdmissionError::ServiceDraining);
        }
        let conn = guard.as_mut().ok_or(AdmissionError::ServiceDraining)?;
        let profile_str = self.inner.profile_id.to_string();
        let command = LogicalCommand::Submit.as_str();

        let admission = run_immediate_tx(conn, &self.inner.closed, |tx| {
            let existing: Option<(i64, String, String, String)> = tx
                .query_row(
                    "SELECT payload_version, semantic_payload_json, task_id, run_id
                     FROM idempotency_receipts
                     WHERE profile_id = ?1 AND command = ?2 AND idempotency_key = ?3",
                    params![&profile_str, command, key.as_str()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )
                .optional()
                .map_err(|e| AdmissionError::Internal(format!("query receipt: {e}")))?;

            if let Some((stored_version, stored_json, task_id_str, run_id_str)) = existing {
                let stored_payload: SemanticSubmitPayload = serde_json::from_str(&stored_json)
                    .map_err(|e| {
                        AdmissionError::Internal(format!("corrupt receipt payload: {e}"))
                    })?;
                if stored_payload.version != stored_version {
                    return Err(AdmissionError::Internal(
                        "receipt payload version mismatch".into(),
                    ));
                }
                check_replay_equivalence(&stored_payload, payload)?;
                let task_id = Uuid::parse_str(&task_id_str)
                    .map_err(|e| AdmissionError::Internal(format!("corrupt task_id: {e}")))?;
                let run_id = Uuid::parse_str(&run_id_str)
                    .map_err(|e| AdmissionError::Internal(format!("corrupt run_id: {e}")))?;
                return Ok(Admission {
                    task_id,
                    run_id,
                    replayed: true,
                });
            }

            let project_status = query_project_grant(tx, &profile_str, &payload.project_id)?;
            let mut source_statuses = Vec::with_capacity(payload.source_ids.len());
            for source_id in &payload.source_ids {
                let status = query_source_grant(tx, &profile_str, &payload.project_id, source_id)?;
                source_statuses.push((source_id.as_str(), status));
            }
            authorize_new_submission(project_status, &source_statuses)?;

            let task_id = Uuid::new_v4();
            let run_id = Uuid::new_v4();
            let now = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
            let task_id_str = task_id.to_string();
            let run_id_str = run_id.to_string();

            let source_ids_json = serde_json::to_string(&payload.source_ids)
                .map_err(|e| AdmissionError::Internal(format!("encode source_ids: {e}")))?;
            let semantic_payload_json = serde_json::to_string(payload)
                .map_err(|e| AdmissionError::Internal(format!("encode semantic payload: {e}")))?;
            let initial_event = initial_admitted_event(run_id, now.clone());

            tx.execute(
                "INSERT INTO tasks (task_id, profile_id, project_id, goal, source_ids_json, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    &task_id_str,
                    &profile_str,
                    &payload.project_id,
                    &payload.goal,
                    &source_ids_json,
                    &now,
                ],
            )
            .map_err(|e| AdmissionError::Internal(format!("insert task: {e}")))?;

            tx.execute(
                "INSERT INTO runs (
                     run_id, task_id, profile_id, attempt_number, parent_run_id,
                     state, cancel_requested, cursor_seq, min_retained_seq, created_at, updated_at
                 )
                 VALUES (?1, ?2, ?3, 1, NULL, 'queued', 0, 1, 1, ?4, ?4)",
                params![&run_id_str, &task_id_str, &profile_str, &now],
            )
            .map_err(|e| AdmissionError::Internal(format!("insert run: {e}")))?;

            tx.execute(
                "INSERT INTO run_events (run_id, seq, event_type, state, occurred_at, payload_json)
                 VALUES (?1, ?2, ?3, 'queued', ?4, '{}')",
                params![
                    &run_id_str,
                    initial_event.seq,
                    &initial_event.event_type,
                    &initial_event.occurred_at,
                ],
            )
            .map_err(|e| AdmissionError::Internal(format!("insert initial event: {e}")))?;

            tx.execute(
                "INSERT INTO idempotency_receipts (
                     profile_id, command, idempotency_key, payload_version,
                     semantic_payload_json, task_id, run_id, created_at
                 )
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    &profile_str,
                    command,
                    key.as_str(),
                    payload.version,
                    &semantic_payload_json,
                    &task_id_str,
                    &run_id_str,
                    &now,
                ],
            )
            .map_err(|e| AdmissionError::Internal(format!("insert receipt: {e}")))?;

            if let Some(selection) = payload.reviewed_report() {
                exec::workflow::admit_reviewed_report_in_tx(
                    tx,
                    &exec::workflow::WfAdmit {
                        run_id: &run_id_str,
                        project_id: &payload.project_id,
                        goal_chars: payload.goal.chars().count(),
                        now: self.inner.clock.now(),
                        selection,
                    },
                )
                .map_err(|failure| match failure {
                    exec::AdmitFailure::Execution(err) => AdmissionError::Execution(err),
                    exec::AdmitFailure::Internal(msg) => AdmissionError::Internal(msg),
                })?;
            }
            if let Some(selection) = &payload.execution {
                exec::admit_selected_in_tx(
                    tx,
                    &exec::AdmitContext {
                        run_id: &run_id_str,
                        project_id: &payload.project_id,
                        goal_chars: payload.goal.chars().count(),
                        now: self.inner.clock.now(),
                    },
                    exec::AdmitMode::Submit(selection),
                )
                .map_err(|failure| match failure {
                    exec::AdmitFailure::Execution(err) => AdmissionError::Execution(err),
                    exec::AdmitFailure::Internal(msg) => AdmissionError::Internal(msg),
                })?;
            }

            Ok(Admission {
                task_id,
                run_id,
                replayed: false,
            })
        })?;
        self.inner.event_notify.notify_waiters();
        Ok(admission)
    }

    /// Reads a run's snapshot and cursor together in one SQLite read transaction.
    pub fn get_run_snapshot(
        &self,
        caller: CallerContext,
        run_id: Uuid,
    ) -> Result<Snapshot, RunError> {
        check_caller_history_access(&caller, self.inner.profile_id)?;
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(RunError::ServiceDraining);
        }
        let mut guard = self
            .inner
            .conn
            .lock()
            .map_err(|_| RunError::Internal("state store mutex poisoned".into()))?;
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(RunError::ServiceDraining);
        }
        let conn = guard.as_mut().ok_or(RunError::ServiceDraining)?;
        let profile_str = self.inner.profile_id.to_string();
        let run_id_str = run_id.to_string();

        run_read_tx(conn, &self.inner.closed, |tx| {
            read_snapshot_in_tx(tx, &profile_str, &run_id_str)
        })
    }

    /// Reads durable events strictly after `after` along with current run state and retention
    /// metadata in one SQLite read transaction.
    pub fn read_events_after(
        &self,
        caller: CallerContext,
        run_id: Uuid,
        after: i64,
    ) -> Result<EventBatch, RunError> {
        check_caller_history_access(&caller, self.inner.profile_id)?;
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(RunError::ServiceDraining);
        }
        let mut guard = self
            .inner
            .conn
            .lock()
            .map_err(|_| RunError::Internal("state store mutex poisoned".into()))?;
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(RunError::ServiceDraining);
        }
        let conn = guard.as_mut().ok_or(RunError::ServiceDraining)?;
        let profile_str = self.inner.profile_id.to_string();
        let run_id_str = run_id.to_string();

        run_read_tx(conn, &self.inner.closed, |tx| {
            let row: Option<(String, i64, i64)> = tx
                .query_row(
                    "SELECT state, cursor_seq, min_retained_seq
                     FROM runs
                     WHERE run_id = ?1 AND profile_id = ?2",
                    params![&run_id_str, &profile_str],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()
                .map_err(|e| RunError::Internal(format!("query run cursor: {e}")))?;

            let Some((state_str, cursor_seq, min_retained_seq)) = row else {
                return Err(RunError::NotFound(format!("run not found: {run_id}")));
            };
            let state = RunState::parse(&state_str)
                .ok_or_else(|| RunError::Internal(format!("corrupt run state: {state_str}")))?;
            validate_cursor(after, cursor_seq, min_retained_seq)?;

            let mut stmt = tx
                .prepare(
                    "SELECT seq, event_type, state, occurred_at
                     FROM run_events
                     WHERE run_id = ?1 AND seq > ?2
                     ORDER BY seq ASC",
                )
                .map_err(|e| RunError::Internal(format!("prepare events query: {e}")))?;
            let rows = stmt
                .query_map(params![&run_id_str, after], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                    ))
                })
                .map_err(|e| RunError::Internal(format!("query events: {e}")))?;

            let mut events = Vec::new();
            for item in rows {
                let (seq, event_type, ev_state_str, occurred_at) =
                    item.map_err(|e| RunError::Internal(format!("read event row: {e}")))?;
                let ev_state = RunState::parse(&ev_state_str).ok_or_else(|| {
                    RunError::Internal(format!("corrupt event state: {ev_state_str}"))
                })?;
                events.push(Event {
                    run_id,
                    seq,
                    event_type,
                    state: ev_state,
                    occurred_at,
                    extra: Default::default(),
                });
            }

            Ok(EventBatch {
                run_id,
                state,
                cursor_seq,
                min_retained_seq,
                events,
            })
        })
    }

    /// Atomically transitions a run's state, advances `cursor_seq`, and appends the durable event
    /// in a single SQLite write transaction.
    pub fn transition_run(
        &self,
        run_id: Uuid,
        next_state: RunState,
        event_kind: EventKind,
        decision: Option<DecisionPrompt>,
        outcome: Option<Outcome>,
    ) -> Result<(Snapshot, Event), RunError> {
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(RunError::ServiceDraining);
        }
        let mut guard = self
            .inner
            .conn
            .lock()
            .map_err(|_| RunError::Internal("state store mutex poisoned".into()))?;
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(RunError::ServiceDraining);
        }
        let conn = guard.as_mut().ok_or(RunError::ServiceDraining)?;
        let profile_str = self.inner.profile_id.to_string();
        let run_id_str = run_id.to_string();

        let result = run_immediate_run_tx(conn, &self.inner.closed, |tx| {
            let current = read_snapshot_in_tx(tx, &profile_str, &run_id_str)?;
            if current.cancel_requested && next_state == RunState::Succeeded {
                return Err(RunError::InvalidRequest(
                    "stop won before final receipt; run cannot succeed".into(),
                ));
            }
            validate_state_transition(
                current.state,
                next_state,
                decision.as_ref(),
                outcome.as_ref(),
            )?;

            let next_seq = current.cursor_seq + 1;
            let now = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
            let event = build_event(run_id, next_seq, event_kind, next_state, now.clone());
            let decision_json = decision
                .as_ref()
                .map(serde_json::to_string)
                .transpose()
                .map_err(|e| RunError::Internal(format!("encode decision: {e}")))?;
            let outcome_json = outcome
                .as_ref()
                .map(serde_json::to_string)
                .transpose()
                .map_err(|e| RunError::Internal(format!("encode outcome: {e}")))?;

            tx.execute(
                "UPDATE runs
                 SET state = ?1, cursor_seq = ?2, decision_json = ?3, outcome_json = ?4, updated_at = ?5
                 WHERE run_id = ?6 AND profile_id = ?7",
                params![
                    next_state.as_str(),
                    next_seq,
                    &decision_json,
                    &outcome_json,
                    &now,
                    &run_id_str,
                    &profile_str,
                ],
            )
            .map_err(|e| RunError::Internal(format!("update run state: {e}")))?;

            tx.execute(
                "INSERT INTO run_events (run_id, seq, event_type, state, occurred_at, payload_json)
                 VALUES (?1, ?2, ?3, ?4, ?5, '{}')",
                params![
                    &run_id_str,
                    event.seq,
                    &event.event_type,
                    event.state.as_str(),
                    &event.occurred_at,
                ],
            )
            .map_err(|e| RunError::Internal(format!("insert run event: {e}")))?;

            let updated = read_snapshot_in_tx(tx, &profile_str, &run_id_str)?;
            Ok((updated, event))
        })?;

        self.inner.event_notify.notify_waiters();
        Ok(result)
    }

    /// Advances `min_retained_seq` and removes durable events strictly before that floor
    /// in a single transaction, then wakes watchers so invalidated streams close cleanly.
    /// Fixture/retention helper; not exposed over HTTP.
    pub fn prune_run_events_before(
        &self,
        run_id: Uuid,
        new_min_retained_seq: i64,
    ) -> Result<Snapshot, RunError> {
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(RunError::ServiceDraining);
        }
        let mut guard = self
            .inner
            .conn
            .lock()
            .map_err(|_| RunError::Internal("state store mutex poisoned".into()))?;
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(RunError::ServiceDraining);
        }
        let conn = guard.as_mut().ok_or(RunError::ServiceDraining)?;
        let profile_str = self.inner.profile_id.to_string();
        let run_id_str = run_id.to_string();

        let snapshot = run_immediate_run_tx(conn, &self.inner.closed, |tx| {
            let current = read_snapshot_in_tx(tx, &profile_str, &run_id_str)?;
            if new_min_retained_seq < current.min_retained_seq
                || new_min_retained_seq > current.cursor_seq
            {
                return Err(RunError::InvalidRequest(format!(
                    "new_min_retained_seq {new_min_retained_seq} out of bounds [{}..={}]",
                    current.min_retained_seq, current.cursor_seq
                )));
            }
            let now = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
            tx.execute(
                "DELETE FROM run_events WHERE run_id = ?1 AND seq < ?2",
                params![&run_id_str, new_min_retained_seq],
            )
            .map_err(|e| RunError::Internal(format!("prune run events: {e}")))?;
            tx.execute(
                "UPDATE runs SET min_retained_seq = ?1, updated_at = ?2
                 WHERE run_id = ?3 AND profile_id = ?4",
                params![new_min_retained_seq, &now, &run_id_str, &profile_str],
            )
            .map_err(|e| RunError::Internal(format!("update min_retained_seq: {e}")))?;
            read_snapshot_in_tx(tx, &profile_str, &run_id_str)
        })?;

        self.inner.event_notify.notify_waiters();
        Ok(snapshot)
    }

    /// Persists or updates the durable publication/effect journal for a run.
    /// Internal/fixture helper; not exposed over HTTP.
    pub fn record_journal_entry(
        &self,
        run_id: Uuid,
        record: &JournalRecord,
    ) -> Result<(), RunError> {
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(RunError::ServiceDraining);
        }
        let mut guard = self
            .inner
            .conn
            .lock()
            .map_err(|_| RunError::Internal("state store mutex poisoned".into()))?;
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(RunError::ServiceDraining);
        }
        let conn = guard.as_mut().ok_or(RunError::ServiceDraining)?;
        let profile_str = self.inner.profile_id.to_string();
        let run_id_str = run_id.to_string();

        run_immediate_run_tx(conn, &self.inner.closed, |tx| {
            // Confirm run belongs to this profile.
            let _ = read_snapshot_in_tx(tx, &profile_str, &run_id_str)?;
            let checks_json = serde_json::to_string(&record.checks)
                .map_err(|e| RunError::Internal(format!("encode journal checks: {e}")))?;
            let evidence_json = serde_json::to_string(&record.evidence)
                .map_err(|e| RunError::Internal(format!("encode journal evidence: {e}")))?;
            let report_json = record
                .report
                .as_ref()
                .map(serde_json::to_string)
                .transpose()
                .map_err(|e| RunError::Internal(format!("encode journal report: {e}")))?;
            let now = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
            tx.execute(
                "INSERT INTO run_journal (
                     run_id, phase, target_id, expected_sha256,
                     checks_json, evidence_json, report_json, updated_at
                 )
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT(run_id) DO UPDATE SET
                     phase = excluded.phase,
                     target_id = excluded.target_id,
                     expected_sha256 = excluded.expected_sha256,
                     checks_json = excluded.checks_json,
                     evidence_json = excluded.evidence_json,
                     report_json = excluded.report_json,
                     updated_at = excluded.updated_at",
                params![
                    &run_id_str,
                    record.effective_phase().as_str(),
                    &record.target_id,
                    &record.expected_sha256,
                    &checks_json,
                    &evidence_json,
                    &report_json,
                    &now,
                ],
            )
            .map_err(|e| RunError::Internal(format!("upsert run_journal: {e}")))?;
            Ok(())
        })
    }

    /// Serializes startup recovery for all nonterminal runs before accepting any mutations.
    /// Never creates new attempts.
    pub fn recover_on_startup(&self) -> Result<usize> {
        self.recover_on_startup_with_probe(None)
    }

    /// Recovery that can positively prove a post-`may_dispatch` CLI effect is gone.
    pub fn recover_on_startup_with_probe(
        &self,
        probe: Option<&dyn crate::execution::EffectProbe>,
    ) -> Result<usize> {
        let mut guard = self
            .inner
            .conn
            .lock()
            .map_err(|_| anyhow::anyhow!("state store mutex poisoned"))?;
        let conn = guard
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("state store closed"))?;
        let profile_str = self.inner.profile_id.to_string();
        let now_dt = self.inner.clock.now();
        let now_str = now_dt.to_rfc3339_opts(SecondsFormat::Secs, true);

        let settled = run_immediate_run_tx(conn, &self.inner.closed, |tx| {
            let mut stmt = tx
                .prepare(
                    "SELECT run_id FROM runs
                     WHERE profile_id = ?1
                       AND state IN ('queued', 'running', 'waiting_for_input', 'verifying')
                     ORDER BY created_at ASC, run_id ASC",
                )
                .map_err(|e| RunError::Internal(format!("prepare recovery query: {e}")))?;
            let run_ids: Vec<String> = stmt
                .query_map(params![&profile_str], |r| r.get(0))
                .map_err(|e| RunError::Internal(format!("query nonterminal runs: {e}")))?
                .collect::<std::result::Result<Vec<_>, _>>()
                .map_err(|e| RunError::Internal(format!("collect nonterminal runs: {e}")))?;
            drop(stmt);

            let mut count = 0usize;
            let mut held_handles: Vec<AttestedArtifact> = Vec::new();
            for run_id_str in run_ids {
                let snap = read_snapshot_in_tx(tx, &profile_str, &run_id_str)?;
                let mut journal = read_journal_in_tx(tx, &run_id_str)?;
                let grants_active = check_run_grants_active_in_tx(
                    tx,
                    &profile_str,
                    &snap.task_id,
                    &run_id_str,
                )?;
                let decision_expired = snap
                    .decision
                    .as_ref()
                    .and_then(|d| DateTime::parse_from_rfc3339(&d.expires_at).ok())
                    .is_some_and(|exp| exp.with_timezone(&Utc) <= now_dt);

                // Step 1 of recovery: classify ownership BEFORE Stop / grant / receipt decisions.
                // - IntentRecorded: prove the target path is absent on disk; if a file already
                //   exists (e.g. crash between MoveFileExW and record_published_ownership) or
                //   absence cannot be proved, downgrade to Ambiguous (digest match alone does
                //   not establish ownership).
                // - PublishedOwned: re-attest live destination Windows file identity and digest
                //   under a read-only handle; if proof is lost, downgrade to Ambiguous even when
                //   Stop was requested or grants were revoked.
                let mut attested_for_run: Option<(String, String, String, AttestedArtifact)> = None;
                let mut updated_journal_phase: Option<JournalPhase> = None;
                if matches!(snap.state, RunState::Running | RunState::Verifying) {
                    match journal.effective_phase() {
                        JournalPhase::IntentRecorded => {
                            let target_rel_path: Option<String> = tx
                                .query_row(
                                    "SELECT target_rel_path FROM run_journal WHERE run_id = ?1",
                                    params![&run_id_str],
                                    |r| r.get(0),
                                )
                                .optional()
                                .map_err(|e| {
                                    RunError::Internal(format!("query intent target path: {e}"))
                                })?
                                .flatten();
                            let proven_absent =
                                match (self.inner.data_root.as_deref(), target_rel_path.as_deref())
                                {
                                    (Some(root), Some(rel_path)) => {
                                        target_artifact_is_proven_absent(root, rel_path)
                                    }
                                    _ => false,
                                };
                            if proven_absent {
                                journal.phase = Some(JournalPhase::EffectAbsent);
                                updated_journal_phase = Some(JournalPhase::EffectAbsent);
                            } else {
                                journal.phase = Some(JournalPhase::Ambiguous);
                                updated_journal_phase = Some(JournalPhase::Ambiguous);
                            }
                        }
                        JournalPhase::PublishedOwned => {
                            #[allow(clippy::type_complexity)]
                            let art_meta: Option<(
                                Option<String>,
                                Option<String>,
                                Option<String>,
                                Option<i64>,
                                Option<i64>,
                                Option<i64>,
                            )> = tx
                                .query_row(
                                    "SELECT target_id, expected_sha256, target_rel_path,
                                            target_volume_serial, target_file_index_high, target_file_index_low
                                     FROM run_journal WHERE run_id = ?1",
                                    params![&run_id_str],
                                    |r| {
                                        Ok((
                                            r.get(0)?,
                                            r.get(1)?,
                                            r.get(2)?,
                                            r.get(3)?,
                                            r.get(4)?,
                                            r.get(5)?,
                                        ))
                                    },
                                )
                                .optional()
                                .map_err(|e| {
                                    RunError::Internal(format!("query journal artifact meta: {e}"))
                                })?;

                            let attested_ok = match (self.inner.data_root.as_deref(), art_meta) {
                                (
                                    Some(root),
                                    Some((Some(ref_id), Some(sha256), Some(rel_path), vol, hi, lo)),
                                ) => {
                                    let stored_id = match (vol, hi, lo) {
                                        (Some(v), Some(h), Some(l)) => Some(WindowsFileIdentity {
                                            volume_serial: v as u32,
                                            file_index_high: h as u32,
                                            file_index_low: l as u32,
                                        }),
                                        _ => None,
                                    };
                                    match attest_owned_artifact(root, &rel_path, stored_id, &sha256)
                                    {
                                        Ok(attested) => {
                                            attested_for_run =
                                                Some((ref_id, sha256, rel_path, attested));
                                            true
                                        }
                                        Err(_) => false,
                                    }
                                }
                                _ => false,
                            };

                            if !attested_ok {
                                journal.phase = Some(JournalPhase::Ambiguous);
                                updated_journal_phase = Some(JournalPhase::Ambiguous);
                            }
                        }
                        _ => {}
                    }
                }

                if let RecoveryAction::Settle {
                    state,
                    outcome,
                    mark_receipt_committed,
                } = classify_restart_run(&snap, decision_expired, grants_active, &journal)
                {
                    // Selected runs that crossed the durable `may_dispatch` marker resolve their
                    // external effect before settlement; an unproven effect keeps the slot held.
                    let mut unresolved = false;
                    if let Some(recovered) = exec::recovery_execution_in_tx(tx, &run_id_str)? {
                        if recovered.dispatched {
                            let resolved = exec::classify_recovered_effect(
                                &recovered, snap.state, snap.run_id, probe,
                            );
                            exec::set_effect_state_in_tx(
                                tx,
                                &run_id_str,
                                if resolved { "resolved" } else { "unresolved" },
                            )?;
                            unresolved = !resolved;
                        }
                    }
                    if exec::workflow::recover_running_steps_in_tx(tx, &run_id_str, snap.run_id, probe)?
                    {
                        unresolved = true;
                    }
                    let (state, mut outcome) =
                        exec::apply_unresolved_override(state, outcome, unresolved);
                    if outcome.evidence.is_empty() {
                        outcome.evidence =
                            read_run_evidence_refs_in_tx(tx, &profile_str, &run_id_str)?;
                    }
                    let next_seq = snap.cursor_seq + 1;
                    let outcome_json = serde_json::to_string(&outcome)
                        .map_err(|e| RunError::Internal(format!("encode recovery outcome: {e}")))?;
                    let event = build_event(
                        snap.run_id,
                        next_seq,
                        EventKind::Settled,
                        state,
                        now_str.clone(),
                    );
                    tx.execute(
                        "UPDATE runs
                         SET state = ?1, cursor_seq = ?2, decision_json = NULL,
                             outcome_json = ?3, updated_at = ?4
                         WHERE run_id = ?5 AND profile_id = ?6",
                        params![
                            state.as_str(),
                            next_seq,
                            &outcome_json,
                            &now_str,
                            &run_id_str,
                            &profile_str,
                        ],
                    )
                    .map_err(|e| RunError::Internal(format!("update recovered run: {e}")))?;

                    tx.execute(
                        "INSERT INTO run_events (run_id, seq, event_type, state, occurred_at, payload_json)
                         VALUES (?1, ?2, ?3, ?4, ?5, '{}')",
                        params![
                            &run_id_str,
                            event.seq,
                            &event.event_type,
                            event.state.as_str(),
                            &event.occurred_at,
                        ],
                    )
                    .map_err(|e| RunError::Internal(format!("insert recovery event: {e}")))?;

                    if snap.state == RunState::WaitingForInput {
                        let dec_status = if decision_expired { "expired" } else { "closed" };
                        tx.execute(
                            "UPDATE run_decisions
                             SET status = ?1, resolved_at = ?2
                             WHERE run_id = ?3 AND status = 'open'",
                            params![dec_status, &now_str, &run_id_str],
                        )
                        .map_err(|e| RunError::Internal(format!("close recovered decision: {e}")))?;
                    }

                    if let Some(new_phase) = updated_journal_phase {
                        tx.execute(
                            "UPDATE run_journal SET phase = ?1, updated_at = ?2
                             WHERE run_id = ?3",
                            params![new_phase.as_str(), &now_str, &run_id_str],
                        )
                        .map_err(|e| {
                            RunError::Internal(format!("update classified journal phase: {e}"))
                        })?;
                    } else if mark_receipt_committed {
                        tx.execute(
                            "UPDATE run_journal SET phase = 'receipt_committed', updated_at = ?1
                             WHERE run_id = ?2",
                            params![&now_str, &run_id_str],
                        )
                        .map_err(|e| RunError::Internal(format!("update recovered journal: {e}")))?;

                        if let Some((ref_id, sha256, rel_path, attested)) = attested_for_run {
                            let project_id: String = tx
                                .query_row(
                                    "SELECT project_id FROM tasks WHERE task_id = ?1",
                                    params![snap.task_id.to_string()],
                                    |r| r.get(0),
                                )
                                .map_err(|e| RunError::Internal(format!("query task project: {e}")))?;
                            let (vol, hi, lo) = match attested.identity {
                                Some(id) => (
                                    Some(id.volume_serial as i64),
                                    Some(id.file_index_high as i64),
                                    Some(id.file_index_low as i64),
                                ),
                                None => (None, None, None),
                            };
                            tx.execute(
                                "INSERT OR IGNORE INTO run_artifacts (
                                     run_id, ref_id, profile_id, project_id, kind, sha256,
                                     media_type, byte_len, storage_rel_path,
                                     volume_serial, file_index_high, file_index_low, created_at
                                 )
                                 VALUES (?1, ?2, ?3, ?4, 'report', ?5, 'text/markdown; charset=utf-8', ?6, ?7, ?8, ?9, ?10, ?11)",
                                params![
                                    &run_id_str,
                                    &ref_id,
                                    &profile_str,
                                    &project_id,
                                    &sha256,
                                    attested.byte_len,
                                    &rel_path,
                                    vol,
                                    hi,
                                    lo,
                                    &now_str,
                                ],
                            )
                            .map_err(|e| RunError::Internal(format!("insert recovered artifact: {e}")))?;
                            held_handles.push(attested);
                        }
                    }
                    count += 1;
                }
            }
            Ok((count, held_handles))
        })
        .map_err(|e| anyhow::anyhow!("startup recovery failed: {e}"))?;

        let (settled_count, _held) = settled;
        if let Some(root) = self.inner.data_root.as_deref() {
            exec::cleanup_stale_run_dirs(root);
        }
        Ok(settled_count)
    }

    /// Idempotent Stop by exact `run_id`. Remains available to the authenticated profile
    /// even after source or project grants have been revoked.
    pub fn stop_run(&self, caller: CallerContext, run_id: Uuid) -> Result<Snapshot, RunError> {
        self.stop_run_inner(caller, run_id, false)
            .map(|(snapshot, _)| snapshot)
    }

    /// Stop that also returns the execution receipt read in the same writer transaction (after
    /// terminal usage settlement), so a v1.1 response carries exactly one committed state.
    pub fn stop_run_with_receipt(
        &self,
        caller: CallerContext,
        run_id: Uuid,
    ) -> Result<(Snapshot, Option<apollo_core::execution::ExecutionReceipt>), RunError> {
        self.stop_run_inner(caller, run_id, true)
    }

    fn stop_run_inner(
        &self,
        caller: CallerContext,
        run_id: Uuid,
        with_receipt: bool,
    ) -> Result<(Snapshot, Option<apollo_core::execution::ExecutionReceipt>), RunError> {
        check_caller_history_access(&caller, self.inner.profile_id)?;
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(RunError::ServiceDraining);
        }
        let mut guard = self
            .inner
            .conn
            .lock()
            .map_err(|_| RunError::Internal("state store mutex poisoned".into()))?;
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(RunError::ServiceDraining);
        }
        let conn = guard.as_mut().ok_or(RunError::ServiceDraining)?;
        let profile_str = self.inner.profile_id.to_string();
        let run_id_str = run_id.to_string();

        let ((snapshot, changed), receipt) = run_immediate_run_tx(
            conn,
            &self.inner.closed,
            |tx| {
                let current = read_snapshot_in_tx(tx, &profile_str, &run_id_str)?;
                let stopped = (|| -> Result<(Snapshot, bool), RunError> {
                    match evaluate_stop(&current)? {
                        StopAction::AlreadyCancelledInFlight => Ok((current, false)),
                        StopAction::MarkCancelRequested => {
                            let next_seq = current.cursor_seq + 1;
                            let now = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
                            let event = build_event(
                                run_id,
                                next_seq,
                                EventKind::CancelRequested,
                                current.state,
                                now.clone(),
                            );
                            tx.execute(
                                "UPDATE runs
                         SET cancel_requested = 1, cursor_seq = ?1, updated_at = ?2
                         WHERE run_id = ?3 AND profile_id = ?4",
                                params![next_seq, &now, &run_id_str, &profile_str],
                            )
                            .map_err(|e| {
                                RunError::Internal(format!("mark cancel_requested: {e}"))
                            })?;
                            tx.execute(
                        "INSERT INTO run_events (run_id, seq, event_type, state, occurred_at, payload_json)
                         VALUES (?1, ?2, ?3, ?4, ?5, '{}')",
                        params![
                            &run_id_str,
                            event.seq,
                            &event.event_type,
                            event.state.as_str(),
                            &event.occurred_at,
                        ],
                    )
                    .map_err(|e| RunError::Internal(format!("insert cancel_requested event: {e}")))?;
                            let updated = read_snapshot_in_tx(tx, &profile_str, &run_id_str)?;
                            Ok((updated, true))
                        }
                        StopAction::SettleCancelled(mut outcome) => {
                            if outcome.evidence.is_empty() {
                                outcome.evidence =
                                    read_run_evidence_refs_in_tx(tx, &profile_str, &run_id_str)?;
                            }
                            let next_seq = current.cursor_seq + 1;
                            let now = self
                                .inner
                                .clock
                                .now()
                                .to_rfc3339_opts(SecondsFormat::Secs, true);
                            let outcome_json = serde_json::to_string(&outcome).map_err(|e| {
                                RunError::Internal(format!("encode stop outcome: {e}"))
                            })?;
                            let event = build_event(
                                run_id,
                                next_seq,
                                EventKind::Settled,
                                RunState::Cancelled,
                                now.clone(),
                            );
                            tx.execute(
                                "UPDATE runs
                         SET cancel_requested = 1, state = 'cancelled', cursor_seq = ?1,
                             decision_json = NULL, outcome_json = ?2, updated_at = ?3
                         WHERE run_id = ?4 AND profile_id = ?5",
                                params![next_seq, &outcome_json, &now, &run_id_str, &profile_str],
                            )
                            .map_err(|e| {
                                RunError::Internal(format!("settle cancelled run: {e}"))
                            })?;
                            tx.execute(
                                "UPDATE run_decisions
                         SET status = 'closed', resolved_at = ?1
                         WHERE run_id = ?2 AND status = 'open'",
                                params![&now, &run_id_str],
                            )
                            .map_err(|e| {
                                RunError::Internal(format!("close open decision on stop: {e}"))
                            })?;
                            tx.execute(
                        "INSERT INTO run_events (run_id, seq, event_type, state, occurred_at, payload_json)
                         VALUES (?1, ?2, ?3, ?4, ?5, '{}')",
                        params![
                            &run_id_str,
                            event.seq,
                            &event.event_type,
                            event.state.as_str(),
                            &event.occurred_at,
                        ],
                    )
                    .map_err(|e| RunError::Internal(format!("insert cancelled event: {e}")))?;
                            let updated = read_snapshot_in_tx(tx, &profile_str, &run_id_str)?;
                            Ok((updated, true))
                        }
                    }
                })()?;
                let receipt = if with_receipt {
                    // Settle terminal usage first so the receipt matches what this tx commits.
                    exec::sweep_terminal_usage(tx)?;
                    exec::read_receipt_for_run(tx, &profile_str, &run_id_str)?
                } else {
                    None
                };
                Ok((stopped, receipt))
            },
        )?;

        if changed {
            self.inner.event_notify.notify_waiters();
        }
        Ok((snapshot, receipt))
    }

    /// Explicit idempotent retry of the latest eligible failed/cancelled/interrupted run.
    /// Preserves all prior attempts by exact `run_id` and commits the new attempt, initial event,
    /// and idempotency receipt atomically.
    pub fn retry_run(
        &self,
        caller: CallerContext,
        target_run_id: Uuid,
        key: &IdempotencyKey,
    ) -> Result<Admission, RunError> {
        self.retry_run_with_protocol(caller, target_run_id, key, true)
    }

    /// Retry with explicit protocol capability: a v1.0 caller cannot retry a selected run.
    pub fn retry_run_with_protocol(
        &self,
        caller: CallerContext,
        target_run_id: Uuid,
        key: &IdempotencyKey,
        execution_enabled: bool,
    ) -> Result<Admission, RunError> {
        check_caller_history_access(&caller, self.inner.profile_id)?;
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(RunError::ServiceDraining);
        }
        let mut guard = self
            .inner
            .conn
            .lock()
            .map_err(|_| RunError::Internal("state store mutex poisoned".into()))?;
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(RunError::ServiceDraining);
        }
        let conn = guard.as_mut().ok_or(RunError::ServiceDraining)?;
        let profile_str = self.inner.profile_id.to_string();
        let command = LogicalCommand::Retry.as_str();
        let incoming_payload = SemanticRetryPayload::new(target_run_id);

        let (admission, created) = run_immediate_run_tx(conn, &self.inner.closed, |tx| {
            let existing: Option<(i64, String, String, String)> = tx
                .query_row(
                    "SELECT payload_version, semantic_payload_json, task_id, run_id
                     FROM idempotency_receipts
                     WHERE profile_id = ?1 AND command = ?2 AND idempotency_key = ?3",
                    params![&profile_str, command, key.as_str()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )
                .optional()
                .map_err(|e| RunError::Internal(format!("query retry receipt: {e}")))?;

            if let Some((stored_version, stored_json, task_id_str, run_id_str)) = existing {
                let stored_payload: SemanticRetryPayload = serde_json::from_str(&stored_json)
                    .map_err(|e| {
                        RunError::Internal(format!("corrupt retry receipt payload: {e}"))
                    })?;
                if stored_payload.version != stored_version {
                    return Err(RunError::Internal(
                        "retry receipt payload version mismatch".into(),
                    ));
                }
                check_retry_replay_equivalence(&stored_payload, &incoming_payload)?;
                let task_id = Uuid::parse_str(&task_id_str)
                    .map_err(|e| RunError::Internal(format!("corrupt task_id: {e}")))?;
                let run_id = Uuid::parse_str(&run_id_str)
                    .map_err(|e| RunError::Internal(format!("corrupt run_id: {e}")))?;
                return Ok((
                    Admission {
                        task_id,
                        run_id,
                        replayed: true,
                    },
                    false,
                ));
            }

            let target_run_str = target_run_id.to_string();
            let target = read_snapshot_in_tx(tx, &profile_str, &target_run_str)?;
            let task_id_str = target.task_id.to_string();

            let mut stmt = tx
                .prepare(
                    "SELECT run_id FROM runs
                     WHERE task_id = ?1 AND profile_id = ?2
                     ORDER BY attempt_number DESC",
                )
                .map_err(|e| RunError::Internal(format!("prepare task runs query: {e}")))?;
            let task_run_ids: Vec<String> = stmt
                .query_map(params![&task_id_str, &profile_str], |r| r.get(0))
                .map_err(|e| RunError::Internal(format!("query task runs: {e}")))?
                .collect::<std::result::Result<Vec<_>, _>>()
                .map_err(|e| RunError::Internal(format!("collect task runs: {e}")))?;
            drop(stmt);

            let mut latest: Option<Snapshot> = None;
            let mut any_active = false;
            let mut any_unresolved_effect = false;
            for rid in &task_run_ids {
                let snap = read_snapshot_in_tx(tx, &profile_str, rid)?;
                let journal = read_journal_in_tx(tx, rid)?;
                if !snap.state.is_terminal() {
                    any_active = true;
                }
                let flagged = snap
                    .outcome
                    .as_ref()
                    .is_some_and(|o| o.reconciliation_required);
                if journal.effective_phase().is_ambiguous_on_restart()
                    || (flagged && !exec::effect_cleared_in_tx(tx, rid)?)
                    || exec::effect_unresolved_in_tx(tx, rid)?
                {
                    any_unresolved_effect = true;
                }
                if latest.is_none() {
                    latest = Some(snap);
                }
            }
            let latest = latest.ok_or_else(|| RunError::NotFound("no runs for task".into()))?;
            validate_retry_target(&target, &latest, any_active, any_unresolved_effect)?;

            // Check active authorization for the task's project and original source_ids.
            let (project_id, source_ids_json, task_goal): (String, String, String) = tx
                .query_row(
                    "SELECT project_id, source_ids_json, goal FROM tasks
                     WHERE task_id = ?1 AND profile_id = ?2",
                    params![&task_id_str, &profile_str],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .map_err(|e| RunError::Internal(format!("query task for retry: {e}")))?;
            let task_goal_chars = task_goal.chars().count();
            let source_ids: Vec<String> = serde_json::from_str(&source_ids_json)
                .map_err(|e| RunError::Internal(format!("decode task source_ids: {e}")))?;

            let project_status = query_project_grant(tx, &profile_str, &project_id)?;
            let mut source_statuses = Vec::with_capacity(source_ids.len());
            for source_id in &source_ids {
                let status = query_source_grant(tx, &profile_str, &project_id, source_id)?;
                source_statuses.push((source_id.as_str(), status));
            }
            authorize_new_submission(project_status, &source_statuses)?;

            let new_run_id = Uuid::new_v4();
            let new_run_id_str = new_run_id.to_string();
            let next_attempt = latest.attempt_number + 1;
            let now = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
            let initial_event = initial_admitted_event(new_run_id, now.clone());
            let semantic_payload_json = serde_json::to_string(&incoming_payload)
                .map_err(|e| RunError::Internal(format!("encode retry payload: {e}")))?;

            tx.execute(
                "INSERT INTO runs (
                     run_id, task_id, profile_id, attempt_number, parent_run_id,
                     state, cancel_requested, cursor_seq, min_retained_seq, created_at, updated_at
                 )
                 VALUES (?1, ?2, ?3, ?4, ?5, 'queued', 0, 1, 1, ?6, ?6)",
                params![
                    &new_run_id_str,
                    &task_id_str,
                    &profile_str,
                    next_attempt,
                    &target_run_str,
                    &now,
                ],
            )
            .map_err(|e| RunError::Internal(format!("insert retry run: {e}")))?;

            tx.execute(
                "INSERT INTO run_events (run_id, seq, event_type, state, occurred_at, payload_json)
                 VALUES (?1, ?2, ?3, 'queued', ?4, '{}')",
                params![
                    &new_run_id_str,
                    initial_event.seq,
                    &initial_event.event_type,
                    &initial_event.occurred_at,
                ],
            )
            .map_err(|e| RunError::Internal(format!("insert retry initial event: {e}")))?;

            tx.execute(
                "INSERT INTO idempotency_receipts (
                     profile_id, command, idempotency_key, payload_version,
                     semantic_payload_json, task_id, run_id, created_at
                 )
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    &profile_str,
                    command,
                    key.as_str(),
                    incoming_payload.version,
                    &semantic_payload_json,
                    &task_id_str,
                    &new_run_id_str,
                    &now,
                ],
            )
            .map_err(|e| RunError::Internal(format!("insert retry receipt: {e}")))?;

            let prior_run_id = &task_run_ids[0];
            if let Some(selection) = exec::workflow::prior_selection_in_tx(tx, prior_run_id)? {
                if !execution_enabled {
                    return Err(RunError::Execution(ExecutionError::CapabilityUnavailable(
                        "retrying a reviewed report requires protocol 1.1".into(),
                    )));
                }
                exec::workflow::admit_reviewed_report_in_tx(
                    tx,
                    &exec::workflow::WfAdmit {
                        run_id: &new_run_id_str,
                        project_id: &project_id,
                        goal_chars: task_goal_chars,
                        now: self.inner.clock.now(),
                        selection: &selection,
                    },
                )
                .map_err(|failure| match failure {
                    exec::AdmitFailure::Execution(err) => RunError::Execution(err),
                    exec::AdmitFailure::Internal(msg) => RunError::Internal(msg),
                })?;
            }
            if exec::run_has_execution_in_tx(tx, prior_run_id)? {
                if !execution_enabled {
                    return Err(RunError::Execution(ExecutionError::CapabilityUnavailable(
                        "retrying a profile-selected run requires protocol 1.1".into(),
                    )));
                }
                exec::admit_selected_in_tx(
                    tx,
                    &exec::AdmitContext {
                        run_id: &new_run_id_str,
                        project_id: &project_id,
                        goal_chars: task_goal_chars,
                        now: self.inner.clock.now(),
                    },
                    exec::AdmitMode::Retry { prior_run_id },
                )
                .map_err(|failure| match failure {
                    exec::AdmitFailure::Execution(err) => RunError::Execution(err),
                    exec::AdmitFailure::Internal(msg) => RunError::Internal(msg),
                })?;
            }

            Ok((
                Admission {
                    task_id: target.task_id,
                    run_id: new_run_id,
                    replayed: false,
                },
                true,
            ))
        })?;

        if created {
            self.inner.event_notify.notify_waiters();
        }
        Ok(admission)
    }

    /// Registers an owner-selected local project folder under an explicit read grant.
    /// Enforces idempotency, Windows handle-based scope validation, and atomic persistence.
    pub fn register_project(
        &self,
        caller: CallerContext,
        key: &IdempotencyKey,
        payload: &SemanticRegisterProjectPayload,
    ) -> Result<ProjectRegistration, ProvisioningError> {
        check_caller_history_access(&caller, self.inner.profile_id)
            .map_err(|e| ProvisioningError::GrantRevoked(e.to_string()))?;
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(ProvisioningError::ServiceDraining);
        }

        let profile_str = self.inner.profile_id.to_string();
        let command = ProvisioningCommand::RegisterProject.as_str();

        // Fast-path idempotency check before filesystem I/O (allows replay after revocation).
        {
            let guard =
                self.inner.conn.lock().map_err(|_| {
                    ProvisioningError::Internal("state store mutex poisoned".into())
                })?;
            if self.inner.closed.load(Ordering::SeqCst) {
                return Err(ProvisioningError::ServiceDraining);
            }
            let conn = guard.as_ref().ok_or(ProvisioningError::ServiceDraining)?;
            if let Some(replayed) =
                lookup_project_registration_receipt(conn, &profile_str, command, key, payload)?
            {
                return Ok(replayed);
            }
        }

        // Validate Windows directory authority boundary outside SQLite write lock.
        let canonical_scope_root =
            validate_scope_root_for_registration(Path::new(&payload.scope_root))
                .map_err(map_source_resolution_to_provisioning)?;

        let mut guard = self
            .inner
            .conn
            .lock()
            .map_err(|_| ProvisioningError::Internal("state store mutex poisoned".into()))?;
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(ProvisioningError::ServiceDraining);
        }
        let conn = guard.as_mut().ok_or(ProvisioningError::ServiceDraining)?;

        run_immediate_tx_provisioning(conn, &self.inner.closed, |tx| {
            if let Some(replayed) =
                lookup_project_registration_receipt(tx, &profile_str, command, key, payload)?
            {
                return Ok(replayed);
            }

            let exists: Option<i64> = tx
                .query_row(
                    "SELECT 1 FROM fixture_projects WHERE profile_id = ?1 AND project_id = ?2",
                    params![&profile_str, &payload.project_id],
                    |row| row.get(0),
                )
                .optional()
                .map_err(|e| ProvisioningError::Internal(format!("query project exists: {e}")))?;
            if exists.is_some() {
                return Err(ProvisioningError::AlreadyExists(format!(
                    "project already registered: {}",
                    payload.project_id
                )));
            }
            if crate::workspace::overlaps_workspace_in(tx, &canonical_scope_root)
                .map_err(|e| ProvisioningError::Internal(e.message()))?
            {
                return Err(ProvisioningError::OverlapsWorkspace);
            }

            let now = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
            tx.execute(
                "INSERT INTO fixture_projects (profile_id, project_id, scope_root, grant_active, created_at, updated_at)
                 VALUES (?1, ?2, ?3, 1, ?4, ?4)",
                params![&profile_str, &payload.project_id, &canonical_scope_root, &now],
            )
            .map_err(|e| ProvisioningError::Internal(format!("insert project: {e}")))?;

            let reg = ProjectRegistration {
                project_id: payload.project_id.clone(),
                scope_root: canonical_scope_root.clone(),
                replayed: false,
                extra: Default::default(),
            };
            let semantic_json = serde_json::to_string(payload).map_err(|e| {
                ProvisioningError::Internal(format!("encode semantic payload: {e}"))
            })?;
            let response_json = serde_json::to_string(&reg).map_err(|e| {
                ProvisioningError::Internal(format!("encode registration response: {e}"))
            })?;

            tx.execute(
                "INSERT INTO provisioning_receipts (
                     profile_id, command, idempotency_key, payload_version,
                     semantic_payload_json, project_id, source_id, response_json, created_at
                 )
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL, ?7, ?8)",
                params![
                    &profile_str,
                    command,
                    key.as_str(),
                    payload.version,
                    &semantic_json,
                    &payload.project_id,
                    &response_json,
                    &now,
                ],
            )
            .map_err(|e| {
                ProvisioningError::Internal(format!("insert provisioning receipt: {e}"))
            })?;

            Ok(reg)
        })
    }

    /// Registers an owner-selected Markdown source inside an active project's scope root.
    /// Enforces idempotency, Windows handle-based scope/content validation, and transactional
    /// project grant recheck before committing.
    pub fn register_source(
        &self,
        caller: CallerContext,
        key: &IdempotencyKey,
        payload: &SemanticRegisterSourcePayload,
    ) -> Result<SourceRegistration, ProvisioningError> {
        check_caller_history_access(&caller, self.inner.profile_id)
            .map_err(|e| ProvisioningError::GrantRevoked(e.to_string()))?;
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(ProvisioningError::ServiceDraining);
        }

        let profile_str = self.inner.profile_id.to_string();
        let command = ProvisioningCommand::RegisterSource.as_str();

        // Fast-path idempotency check + project scope lookup before filesystem I/O.
        let scope_root: String = {
            let guard =
                self.inner.conn.lock().map_err(|_| {
                    ProvisioningError::Internal("state store mutex poisoned".into())
                })?;
            if self.inner.closed.load(Ordering::SeqCst) {
                return Err(ProvisioningError::ServiceDraining);
            }
            let conn = guard.as_ref().ok_or(ProvisioningError::ServiceDraining)?;
            if let Some(replayed) =
                lookup_source_registration_receipt(conn, &profile_str, command, key, payload)?
            {
                return Ok(replayed);
            }

            let row: Option<(i64, Option<String>)> = conn
                .query_row(
                    "SELECT grant_active, scope_root FROM fixture_projects
                     WHERE profile_id = ?1 AND project_id = ?2",
                    params![&profile_str, &payload.project_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(|e| ProvisioningError::Internal(format!("query project scope: {e}")))?;

            let Some((grant_active, scope_root)) = row else {
                return Err(ProvisioningError::NotFound(format!(
                    "project not found: {}",
                    payload.project_id
                )));
            };
            if grant_active == 0 {
                return Err(ProvisioningError::GrantRevoked(format!(
                    "project grant revoked: {}",
                    payload.project_id
                )));
            }
            match scope_root.filter(|s| !s.is_empty()) {
                Some(root) => root,
                None => {
                    return Err(ProvisioningError::ScopeEscape(format!(
                        "project has no trusted scope root: {}",
                        payload.project_id
                    )));
                }
            }
        };

        // Validate source file inside scope_root using Windows handle-based boundary outside lock.
        let rel_path = validate_scoped_markdown_for_registration(
            Path::new(&scope_root),
            Path::new(&payload.path),
        )
        .map_err(map_source_resolution_to_provisioning)?;

        let mut guard = self
            .inner
            .conn
            .lock()
            .map_err(|_| ProvisioningError::Internal("state store mutex poisoned".into()))?;
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(ProvisioningError::ServiceDraining);
        }
        let conn = guard.as_mut().ok_or(ProvisioningError::ServiceDraining)?;

        run_immediate_tx_provisioning(conn, &self.inner.closed, |tx| {
            if let Some(replayed) =
                lookup_source_registration_receipt(tx, &profile_str, command, key, payload)?
            {
                return Ok(replayed);
            }

            // Transactional grant & scope recheck.
            let proj: Option<(i64, Option<String>)> = tx
                .query_row(
                    "SELECT grant_active, scope_root FROM fixture_projects
                     WHERE profile_id = ?1 AND project_id = ?2",
                    params![&profile_str, &payload.project_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(|e| ProvisioningError::Internal(format!("recheck project: {e}")))?;
            let Some((grant_active, current_scope)) = proj else {
                return Err(ProvisioningError::NotFound(format!(
                    "project not found: {}",
                    payload.project_id
                )));
            };
            if grant_active == 0 {
                return Err(ProvisioningError::GrantRevoked(format!(
                    "project grant revoked: {}",
                    payload.project_id
                )));
            }
            if current_scope.as_deref() != Some(scope_root.as_str()) {
                return Err(ProvisioningError::ScopeEscape(format!(
                    "project scope changed during registration: {}",
                    payload.project_id
                )));
            }

            let exists: Option<i64> = tx
                .query_row(
                    "SELECT 1 FROM fixture_sources
                     WHERE profile_id = ?1 AND project_id = ?2 AND source_id = ?3",
                    params![&profile_str, &payload.project_id, &payload.source_id],
                    |row| row.get(0),
                )
                .optional()
                .map_err(|e| ProvisioningError::Internal(format!("query source exists: {e}")))?;
            if exists.is_some() {
                return Err(ProvisioningError::AlreadyExists(format!(
                    "source already registered: {}/{}",
                    payload.project_id, payload.source_id
                )));
            }
            let source_abs = format!(
                "{}\\{}",
                scope_root.trim_end_matches('\\'),
                rel_path.replace('/', "\\")
            );
            if crate::workspace::overlaps_workspace_in(tx, &source_abs)
                .map_err(|e| ProvisioningError::Internal(e.message()))?
            {
                return Err(ProvisioningError::OverlapsWorkspace);
            }

            let now = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
            tx.execute(
                "INSERT INTO fixture_sources (
                     profile_id, project_id, source_id, source_path,
                     grant_active, registration_rev, created_at, updated_at
                 )
                 VALUES (?1, ?2, ?3, ?4, 1, 1, ?5, ?5)",
                params![
                    &profile_str,
                    &payload.project_id,
                    &payload.source_id,
                    &rel_path,
                    &now,
                ],
            )
            .map_err(|e| ProvisioningError::Internal(format!("insert source: {e}")))?;

            let reg = SourceRegistration {
                project_id: payload.project_id.clone(),
                source_id: payload.source_id.clone(),
                path: rel_path.clone(),
                registration_rev: 1,
                replayed: false,
                extra: Default::default(),
            };
            let semantic_json = serde_json::to_string(payload).map_err(|e| {
                ProvisioningError::Internal(format!("encode semantic payload: {e}"))
            })?;
            let response_json = serde_json::to_string(&reg).map_err(|e| {
                ProvisioningError::Internal(format!("encode registration response: {e}"))
            })?;

            tx.execute(
                "INSERT INTO provisioning_receipts (
                     profile_id, command, idempotency_key, payload_version,
                     semantic_payload_json, project_id, source_id, response_json, created_at
                 )
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    &profile_str,
                    command,
                    key.as_str(),
                    payload.version,
                    &semantic_json,
                    &payload.project_id,
                    &payload.source_id,
                    &response_json,
                    &now,
                ],
            )
            .map_err(|e| {
                ProvisioningError::Internal(format!("insert provisioning receipt: {e}"))
            })?;

            Ok(reg)
        })
    }

    pub fn list_projects(&self, caller: CallerContext) -> Result<ProjectList, ProvisioningError> {
        check_caller_history_access(&caller, self.inner.profile_id)
            .map_err(|e| ProvisioningError::GrantRevoked(e.to_string()))?;
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(ProvisioningError::ServiceDraining);
        }
        let mut guard = self
            .inner
            .conn
            .lock()
            .map_err(|_| ProvisioningError::Internal("state store mutex poisoned".into()))?;
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(ProvisioningError::ServiceDraining);
        }
        let conn = guard.as_mut().ok_or(ProvisioningError::ServiceDraining)?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Deferred)
            .map_err(|e| ProvisioningError::Internal(format!("begin read tx: {e}")))?;
        let profile_str = self.inner.profile_id.to_string();
        let mut stmt = tx
            .prepare(
                "SELECT project_id, scope_root, grant_active, created_at, updated_at
                 FROM fixture_projects
                 WHERE profile_id = ?1 AND grant_active = 1
                 ORDER BY project_id ASC",
            )
            .map_err(|e| ProvisioningError::Internal(format!("prepare list projects: {e}")))?;
        let rows = stmt
            .query_map(params![&profile_str], |row| {
                Ok(ProjectRecord {
                    project_id: row.get(0)?,
                    scope_root: row.get(1)?,
                    grant_active: row.get::<_, i64>(2)? != 0,
                    created_at: row.get(3)?,
                    updated_at: row.get(4)?,
                    extra: Default::default(),
                })
            })
            .map_err(|e| ProvisioningError::Internal(format!("query list projects: {e}")))?;
        let mut projects = Vec::new();
        for item in rows {
            projects.push(
                item.map_err(|e| ProvisioningError::Internal(format!("read project row: {e}")))?,
            );
        }
        Ok(ProjectList {
            projects,
            extra: Default::default(),
        })
    }

    pub fn get_project(
        &self,
        caller: CallerContext,
        project_id: &str,
    ) -> Result<ProjectRecord, ProvisioningError> {
        check_caller_history_access(&caller, self.inner.profile_id)
            .map_err(|e| ProvisioningError::GrantRevoked(e.to_string()))?;
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(ProvisioningError::ServiceDraining);
        }
        let mut guard = self
            .inner
            .conn
            .lock()
            .map_err(|_| ProvisioningError::Internal("state store mutex poisoned".into()))?;
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(ProvisioningError::ServiceDraining);
        }
        let conn = guard.as_mut().ok_or(ProvisioningError::ServiceDraining)?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Deferred)
            .map_err(|e| ProvisioningError::Internal(format!("begin read tx: {e}")))?;
        let profile_str = self.inner.profile_id.to_string();
        let row: Option<ProjectRecord> = tx
            .query_row(
                "SELECT project_id, scope_root, grant_active, created_at, updated_at
                 FROM fixture_projects
                 WHERE profile_id = ?1 AND project_id = ?2",
                params![&profile_str, project_id],
                |row| {
                    Ok(ProjectRecord {
                        project_id: row.get(0)?,
                        scope_root: row.get(1)?,
                        grant_active: row.get::<_, i64>(2)? != 0,
                        created_at: row.get(3)?,
                        updated_at: row.get(4)?,
                        extra: Default::default(),
                    })
                },
            )
            .optional()
            .map_err(|e| ProvisioningError::Internal(format!("query project: {e}")))?;
        let Some(record) = row else {
            return Err(ProvisioningError::NotFound(format!(
                "project not found: {project_id}"
            )));
        };
        if !record.grant_active {
            return Err(ProvisioningError::GrantRevoked(format!(
                "project grant revoked: {project_id}"
            )));
        }
        Ok(record)
    }

    pub fn list_sources(
        &self,
        caller: CallerContext,
        project_id: &str,
    ) -> Result<SourceList, ProvisioningError> {
        check_caller_history_access(&caller, self.inner.profile_id)
            .map_err(|e| ProvisioningError::GrantRevoked(e.to_string()))?;
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(ProvisioningError::ServiceDraining);
        }
        let mut guard = self
            .inner
            .conn
            .lock()
            .map_err(|_| ProvisioningError::Internal("state store mutex poisoned".into()))?;
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(ProvisioningError::ServiceDraining);
        }
        let conn = guard.as_mut().ok_or(ProvisioningError::ServiceDraining)?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Deferred)
            .map_err(|e| ProvisioningError::Internal(format!("begin read tx: {e}")))?;
        let profile_str = self.inner.profile_id.to_string();

        let proj_active: Option<i64> = tx
            .query_row(
                "SELECT grant_active FROM fixture_projects
                 WHERE profile_id = ?1 AND project_id = ?2",
                params![&profile_str, project_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| ProvisioningError::Internal(format!("query project: {e}")))?;
        match proj_active {
            None => {
                return Err(ProvisioningError::NotFound(format!(
                    "project not found: {project_id}"
                )));
            }
            Some(0) => {
                return Err(ProvisioningError::GrantRevoked(format!(
                    "project grant revoked: {project_id}"
                )));
            }
            Some(_) => {}
        }

        let mut stmt = tx
            .prepare(
                "SELECT project_id, source_id, source_path, grant_active, registration_rev, created_at, updated_at
                 FROM fixture_sources
                 WHERE profile_id = ?1 AND project_id = ?2 AND grant_active = 1
                 ORDER BY source_id ASC",
            )
            .map_err(|e| ProvisioningError::Internal(format!("prepare list sources: {e}")))?;
        let rows = stmt
            .query_map(params![&profile_str, project_id], |row| {
                Ok(SourceRecord {
                    project_id: row.get(0)?,
                    source_id: row.get(1)?,
                    path: row.get(2)?,
                    grant_active: row.get::<_, i64>(3)? != 0,
                    registration_rev: row.get(4)?,
                    created_at: row.get(5)?,
                    updated_at: row.get(6)?,
                    extra: Default::default(),
                })
            })
            .map_err(|e| ProvisioningError::Internal(format!("query list sources: {e}")))?;
        let mut sources = Vec::new();
        for item in rows {
            sources.push(
                item.map_err(|e| ProvisioningError::Internal(format!("read source row: {e}")))?,
            );
        }
        Ok(SourceList {
            project_id: project_id.to_string(),
            sources,
            extra: Default::default(),
        })
    }

    pub fn get_source(
        &self,
        caller: CallerContext,
        project_id: &str,
        source_id: &str,
    ) -> Result<SourceRecord, ProvisioningError> {
        check_caller_history_access(&caller, self.inner.profile_id)
            .map_err(|e| ProvisioningError::GrantRevoked(e.to_string()))?;
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(ProvisioningError::ServiceDraining);
        }
        let mut guard = self
            .inner
            .conn
            .lock()
            .map_err(|_| ProvisioningError::Internal("state store mutex poisoned".into()))?;
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(ProvisioningError::ServiceDraining);
        }
        let conn = guard.as_mut().ok_or(ProvisioningError::ServiceDraining)?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Deferred)
            .map_err(|e| ProvisioningError::Internal(format!("begin read tx: {e}")))?;
        let profile_str = self.inner.profile_id.to_string();

        let proj_active: Option<i64> = tx
            .query_row(
                "SELECT grant_active FROM fixture_projects
                 WHERE profile_id = ?1 AND project_id = ?2",
                params![&profile_str, project_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| ProvisioningError::Internal(format!("query project: {e}")))?;
        match proj_active {
            None => {
                return Err(ProvisioningError::NotFound(format!(
                    "project not found: {project_id}"
                )));
            }
            Some(0) => {
                return Err(ProvisioningError::GrantRevoked(format!(
                    "project grant revoked: {project_id}"
                )));
            }
            Some(_) => {}
        }

        let row: Option<SourceRecord> = tx
            .query_row(
                "SELECT project_id, source_id, source_path, grant_active, registration_rev, created_at, updated_at
                 FROM fixture_sources
                 WHERE profile_id = ?1 AND project_id = ?2 AND source_id = ?3",
                params![&profile_str, project_id, source_id],
                |row| {
                    Ok(SourceRecord {
                        project_id: row.get(0)?,
                        source_id: row.get(1)?,
                        path: row.get(2)?,
                        grant_active: row.get::<_, i64>(3)? != 0,
                        registration_rev: row.get(4)?,
                        created_at: row.get(5)?,
                        updated_at: row.get(6)?,
                        extra: Default::default(),
                    })
                },
            )
            .optional()
            .map_err(|e| ProvisioningError::Internal(format!("query source: {e}")))?;

        let Some(record) = row else {
            let elsewhere: Option<String> = tx
                .query_row(
                    "SELECT project_id FROM fixture_sources
                     WHERE profile_id = ?1 AND source_id = ?2 LIMIT 1",
                    params![&profile_str, source_id],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|e| {
                    ProvisioningError::Internal(format!("query cross-project source: {e}"))
                })?;
            if elsewhere.is_some() {
                return Err(ProvisioningError::GrantRevoked(format!(
                    "cross-project source denied: {source_id}"
                )));
            }
            return Err(ProvisioningError::NotFound(format!(
                "source not found: {project_id}/{source_id}"
            )));
        };

        if !record.grant_active {
            return Err(ProvisioningError::GrantRevoked(format!(
                "source grant revoked: {project_id}/{source_id}"
            )));
        }

        Ok(record)
    }

    pub fn revoke_project(
        &self,
        caller: CallerContext,
        project_id: &str,
    ) -> Result<GrantRevocation, ProvisioningError> {
        check_caller_history_access(&caller, self.inner.profile_id)
            .map_err(|e| ProvisioningError::GrantRevoked(e.to_string()))?;
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(ProvisioningError::ServiceDraining);
        }
        let mut guard = self
            .inner
            .conn
            .lock()
            .map_err(|_| ProvisioningError::Internal("state store mutex poisoned".into()))?;
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(ProvisioningError::ServiceDraining);
        }
        let conn = guard.as_mut().ok_or(ProvisioningError::ServiceDraining)?;
        let profile_str = self.inner.profile_id.to_string();

        run_immediate_tx_provisioning(conn, &self.inner.closed, |tx| {
            let active: Option<i64> = tx
                .query_row(
                    "SELECT grant_active FROM fixture_projects
                     WHERE profile_id = ?1 AND project_id = ?2",
                    params![&profile_str, project_id],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|e| ProvisioningError::Internal(format!("query project grant: {e}")))?;
            let Some(active) = active else {
                return Err(ProvisioningError::NotFound(format!(
                    "project not found: {project_id}"
                )));
            };
            if active == 0 {
                return Ok(GrantRevocation {
                    project_id: project_id.to_string(),
                    source_id: None,
                    grant_active: false,
                    already_revoked: true,
                    extra: Default::default(),
                });
            }
            let now = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
            tx.execute(
                "UPDATE fixture_projects SET grant_active = 0, updated_at = ?3
                 WHERE profile_id = ?1 AND project_id = ?2",
                params![&profile_str, project_id, &now],
            )
            .map_err(|e| ProvisioningError::Internal(format!("revoke project: {e}")))?;
            Ok(GrantRevocation {
                project_id: project_id.to_string(),
                source_id: None,
                grant_active: false,
                already_revoked: false,
                extra: Default::default(),
            })
        })
    }

    pub fn revoke_source(
        &self,
        caller: CallerContext,
        project_id: &str,
        source_id: &str,
    ) -> Result<GrantRevocation, ProvisioningError> {
        check_caller_history_access(&caller, self.inner.profile_id)
            .map_err(|e| ProvisioningError::GrantRevoked(e.to_string()))?;
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(ProvisioningError::ServiceDraining);
        }
        let mut guard = self
            .inner
            .conn
            .lock()
            .map_err(|_| ProvisioningError::Internal("state store mutex poisoned".into()))?;
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(ProvisioningError::ServiceDraining);
        }
        let conn = guard.as_mut().ok_or(ProvisioningError::ServiceDraining)?;
        let profile_str = self.inner.profile_id.to_string();

        run_immediate_tx_provisioning(conn, &self.inner.closed, |tx| {
            let proj: Option<i64> = tx
                .query_row(
                    "SELECT 1 FROM fixture_projects
                     WHERE profile_id = ?1 AND project_id = ?2",
                    params![&profile_str, project_id],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|e| ProvisioningError::Internal(format!("query project: {e}")))?;
            if proj.is_none() {
                return Err(ProvisioningError::NotFound(format!(
                    "project not found: {project_id}"
                )));
            }

            let active: Option<i64> = tx
                .query_row(
                    "SELECT grant_active FROM fixture_sources
                     WHERE profile_id = ?1 AND project_id = ?2 AND source_id = ?3",
                    params![&profile_str, project_id, source_id],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|e| ProvisioningError::Internal(format!("query source grant: {e}")))?;

            let Some(active) = active else {
                let elsewhere: Option<String> = tx
                    .query_row(
                        "SELECT project_id FROM fixture_sources
                         WHERE profile_id = ?1 AND source_id = ?2 LIMIT 1",
                        params![&profile_str, source_id],
                        |r| r.get(0),
                    )
                    .optional()
                    .map_err(|e| {
                        ProvisioningError::Internal(format!("query cross-project source: {e}"))
                    })?;
                if elsewhere.is_some() {
                    return Err(ProvisioningError::GrantRevoked(format!(
                        "cross-project source denied: {source_id}"
                    )));
                }
                return Err(ProvisioningError::NotFound(format!(
                    "source not found: {project_id}/{source_id}"
                )));
            };

            if active == 0 {
                return Ok(GrantRevocation {
                    project_id: project_id.to_string(),
                    source_id: Some(source_id.to_string()),
                    grant_active: false,
                    already_revoked: true,
                    extra: Default::default(),
                });
            }

            let now = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
            tx.execute(
                "UPDATE fixture_sources
                 SET grant_active = 0, registration_rev = registration_rev + 1, updated_at = ?4
                 WHERE profile_id = ?1 AND project_id = ?2 AND source_id = ?3",
                params![&profile_str, project_id, source_id, &now],
            )
            .map_err(|e| ProvisioningError::Internal(format!("revoke source: {e}")))?;
            Ok(GrantRevocation {
                project_id: project_id.to_string(),
                source_id: Some(source_id.to_string()),
                grant_active: false,
                already_revoked: false,
                extra: Default::default(),
            })
        })
    }

    /// Synthetic profile fixture helper: registers (or re-activates) a project grant.
    /// Not exposed over HTTP.
    pub fn register_fixture_project(&self, project_id: &str) -> Result<()> {
        self.register_fixture_project_inner(project_id, None)
    }

    /// Synthetic profile fixture helper: registers (or re-activates) a project grant with a
    /// trusted local filesystem scope root. Not exposed over HTTP.
    pub fn register_fixture_project_with_scope(
        &self,
        project_id: &str,
        scope_root: &Path,
    ) -> Result<()> {
        let scope_str = scope_root
            .to_str()
            .ok_or_else(|| anyhow::anyhow!("non-UTF-8 scope_root path"))?;
        self.register_fixture_project_inner(project_id, Some(scope_str))
    }

    fn register_fixture_project_inner(
        &self,
        project_id: &str,
        scope_root: Option<&str>,
    ) -> Result<()> {
        let mut guard = self
            .inner
            .conn
            .lock()
            .map_err(|_| anyhow::anyhow!("state store mutex poisoned"))?;
        let conn = guard
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("state store closed"))?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
        tx.execute(
            "INSERT INTO fixture_projects (profile_id, project_id, scope_root, grant_active, created_at, updated_at)
             VALUES (?1, ?2, ?3, 1, ?4, ?4)
             ON CONFLICT(profile_id, project_id) DO UPDATE SET
                 scope_root = COALESCE(excluded.scope_root, fixture_projects.scope_root),
                 grant_active = 1,
                 updated_at = excluded.updated_at",
            params![self.inner.profile_id.to_string(), project_id, scope_root, &now],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Synthetic profile fixture helper: registers (or re-activates) a source read grant under a project.
    /// Not exposed over HTTP.
    pub fn register_fixture_source(
        &self,
        project_id: &str,
        source_id: &str,
        source_path: Option<&str>,
    ) -> Result<()> {
        let mut guard = self
            .inner
            .conn
            .lock()
            .map_err(|_| anyhow::anyhow!("state store mutex poisoned"))?;
        let conn = guard
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("state store closed"))?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
        tx.execute(
            "INSERT INTO fixture_sources (profile_id, project_id, source_id, source_path, grant_active, registration_rev, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, 1, 1, ?5, ?5)
             ON CONFLICT(profile_id, project_id, source_id) DO UPDATE SET
                 source_path = excluded.source_path,
                 grant_active = 1,
                 registration_rev = fixture_sources.registration_rev + 1,
                 updated_at = excluded.updated_at",
            params![
                self.inner.profile_id.to_string(),
                project_id,
                source_id,
                source_path,
                &now
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Synthetic profile fixture helper: revokes a project grant.
    /// Not exposed over HTTP.
    pub fn revoke_fixture_project(&self, project_id: &str) -> Result<()> {
        let mut guard = self
            .inner
            .conn
            .lock()
            .map_err(|_| anyhow::anyhow!("state store mutex poisoned"))?;
        let conn = guard
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("state store closed"))?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
        let updated = tx.execute(
            "UPDATE fixture_projects SET grant_active = 0, updated_at = ?3
             WHERE profile_id = ?1 AND project_id = ?2",
            params![self.inner.profile_id.to_string(), project_id, &now],
        )?;
        if updated == 0 {
            bail!("fixture project not found: {project_id}");
        }
        tx.commit()?;
        Ok(())
    }

    /// Synthetic profile fixture helper: revokes a source read grant.
    /// Not exposed over HTTP.
    pub fn revoke_fixture_source(&self, project_id: &str, source_id: &str) -> Result<()> {
        let mut guard = self
            .inner
            .conn
            .lock()
            .map_err(|_| anyhow::anyhow!("state store mutex poisoned"))?;
        let conn = guard
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("state store closed"))?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
        let updated = tx.execute(
            "UPDATE fixture_sources
             SET grant_active = 0, registration_rev = registration_rev + 1, updated_at = ?4
             WHERE profile_id = ?1 AND project_id = ?2 AND source_id = ?3",
            params![
                self.inner.profile_id.to_string(),
                project_id,
                source_id,
                &now
            ],
        )?;
        if updated == 0 {
            bail!("fixture source not found: {project_id}/{source_id}");
        }
        tx.commit()?;
        Ok(())
    }

    /// Looks up a registered source under the profile and project, verifying active project and
    /// source grants and non-null trusted scope/path bindings.
    pub fn lookup_authorized_source(
        &self,
        project_id: &str,
        source_id: &str,
    ) -> Result<AuthorizedSourceRecord, SourceResolutionError> {
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(SourceResolutionError::ServiceDraining);
        }
        let mut guard =
            self.inner.conn.lock().map_err(|_| {
                SourceResolutionError::Internal("state store mutex poisoned".into())
            })?;
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(SourceResolutionError::ServiceDraining);
        }
        let conn = guard
            .as_mut()
            .ok_or(SourceResolutionError::ServiceDraining)?;
        let profile_str = self.inner.profile_id.to_string();

        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Deferred)
            .map_err(|e| SourceResolutionError::Internal(format!("begin read tx: {e}")))?;

        let project_row: Option<(i64, Option<String>)> = tx
            .query_row(
                "SELECT grant_active, scope_root FROM fixture_projects
                 WHERE profile_id = ?1 AND project_id = ?2",
                params![&profile_str, project_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|e| SourceResolutionError::Internal(format!("query fixture_projects: {e}")))?;

        let Some((proj_active, scope_root)) = project_row else {
            return Err(SourceResolutionError::GrantRevoked(format!(
                "project not registered: {project_id}"
            )));
        };
        if proj_active == 0 {
            return Err(SourceResolutionError::GrantRevoked(format!(
                "project grant revoked: {project_id}"
            )));
        }
        let Some(scope_root) = scope_root.filter(|s| !s.is_empty()) else {
            return Err(SourceResolutionError::ScopeEscape(format!(
                "project has no trusted scope root: {project_id}"
            )));
        };

        let source_row: Option<(Option<String>, i64, i64)> = tx
            .query_row(
                "SELECT source_path, grant_active, registration_rev FROM fixture_sources
                 WHERE profile_id = ?1 AND project_id = ?2 AND source_id = ?3",
                params![&profile_str, project_id, source_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(|e| SourceResolutionError::Internal(format!("query fixture_sources: {e}")))?;

        let Some((source_path, src_active, registration_rev)) = source_row else {
            // Distinguish cross-project source reference from completely unknown source ID.
            let exists_elsewhere: Option<String> = tx
                .query_row(
                    "SELECT project_id FROM fixture_sources
                     WHERE profile_id = ?1 AND source_id = ?2 LIMIT 1",
                    params![&profile_str, source_id],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|e| {
                    SourceResolutionError::Internal(format!("query cross-project source: {e}"))
                })?;
            if exists_elsewhere.is_some() {
                return Err(SourceResolutionError::CrossProjectDenied(format!(
                    "source '{source_id}' is not registered under project '{project_id}'"
                )));
            }
            return Err(SourceResolutionError::NotFound(format!(
                "source not registered: {project_id}/{source_id}"
            )));
        };

        if src_active == 0 {
            return Err(SourceResolutionError::GrantRevoked(format!(
                "source grant revoked: {project_id}/{source_id}"
            )));
        }
        let Some(source_path) = source_path.filter(|s| !s.is_empty()) else {
            return Err(SourceResolutionError::InvalidInput(format!(
                "source has no registered path: {project_id}/{source_id}"
            )));
        };

        Ok(AuthorizedSourceRecord {
            profile_id: self.inner.profile_id,
            project_id: project_id.to_string(),
            scope_root,
            source_id: source_id.to_string(),
            source_path,
            registration_rev,
        })
    }

    /// Serializes final grant/registration consistency check with run state and commits
    /// an immutable pinned source record into `run_evidence`.
    pub fn commit_pinned_source(
        &self,
        pin: PinSourceCommit,
    ) -> Result<PinnedEvidenceRecord, SourceResolutionError> {
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(SourceResolutionError::ServiceDraining);
        }
        let mut guard =
            self.inner.conn.lock().map_err(|_| {
                SourceResolutionError::Internal("state store mutex poisoned".into())
            })?;
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(SourceResolutionError::ServiceDraining);
        }
        let conn = guard
            .as_mut()
            .ok_or(SourceResolutionError::ServiceDraining)?;
        let profile_str = self.inner.profile_id.to_string();
        let run_id_str = pin.run_id.to_string();
        let ref_id_str = pin.ref_id.to_string();

        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| SourceResolutionError::Internal(format!("begin pin tx: {e}")))?;

        // 1. Verify run is still active/nonterminal and not cancel_requested.
        let run_row: Option<(String, i64)> = tx
            .query_row(
                "SELECT state, cancel_requested FROM runs
                 WHERE run_id = ?1 AND profile_id = ?2",
                params![&run_id_str, &profile_str],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|e| SourceResolutionError::Internal(format!("query run for pin: {e}")))?;

        let Some((state_str, cancel_requested)) = run_row else {
            return Err(SourceResolutionError::RunNotActive(format!(
                "run not found: {}",
                pin.run_id
            )));
        };
        let state = RunState::parse(&state_str).ok_or_else(|| {
            SourceResolutionError::Internal(format!("corrupt state: {state_str}"))
        })?;
        if state.is_terminal() || cancel_requested != 0 {
            return Err(SourceResolutionError::RunNotActive(format!(
                "run {} is no longer active (state={state_str}, cancel_requested={cancel_requested})",
                pin.run_id
            )));
        }

        // 2. Recheck project grant and trusted scope_root consistency.
        let proj_row: Option<(i64, Option<String>)> = tx
            .query_row(
                "SELECT grant_active, scope_root FROM fixture_projects
                 WHERE profile_id = ?1 AND project_id = ?2",
                params![&profile_str, &pin.project_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|e| SourceResolutionError::Internal(format!("recheck project grant: {e}")))?;
        let Some((proj_active, scope_root)) = proj_row else {
            return Err(SourceResolutionError::GrantRevoked(format!(
                "project removed: {}",
                pin.project_id
            )));
        };
        if proj_active == 0 {
            return Err(SourceResolutionError::GrantRevoked(format!(
                "project grant revoked before pin commit: {}",
                pin.project_id
            )));
        }
        if scope_root.as_deref() != Some(pin.expected_scope_root.as_str()) {
            return Err(SourceResolutionError::SourceReplaced(
                "project scope_root changed during source resolution".into(),
            ));
        }

        // 3. Recheck source grant, path, and registration_rev consistency.
        let src_row: Option<(Option<String>, i64, i64)> = tx
            .query_row(
                "SELECT source_path, grant_active, registration_rev FROM fixture_sources
                 WHERE profile_id = ?1 AND project_id = ?2 AND source_id = ?3",
                params![&profile_str, &pin.project_id, &pin.source_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(|e| SourceResolutionError::Internal(format!("recheck source grant: {e}")))?;
        let Some((src_path, src_active, reg_rev)) = src_row else {
            return Err(SourceResolutionError::GrantRevoked(format!(
                "source removed before pin commit: {}/{}",
                pin.project_id, pin.source_id
            )));
        };
        if src_active == 0 {
            return Err(SourceResolutionError::GrantRevoked(format!(
                "source grant revoked before pin commit: {}/{}",
                pin.project_id, pin.source_id
            )));
        }
        if src_path.as_deref() != Some(pin.expected_source_path.as_str())
            || reg_rev != pin.expected_registration_rev
        {
            return Err(SourceResolutionError::SourceReplaced(format!(
                "source registration changed during resolution: {}/{}",
                pin.project_id, pin.source_id
            )));
        }

        let now = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
        let (vol, idx_hi, idx_lo) = match pin.file_identity {
            Some(id) => (
                Some(id.volume_serial as i64),
                Some(id.file_index_high as i64),
                Some(id.file_index_low as i64),
            ),
            None => (None, None, None),
        };

        tx.execute(
            "INSERT INTO run_evidence (
                 run_id, ref_id, profile_id, project_id, source_id, source_order,
                 kind, sha256, media_type, byte_len, storage_rel_path,
                 volume_serial, file_index_high, file_index_low, created_at
             )
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'source_snapshot', ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
            params![
                &run_id_str,
                &ref_id_str,
                &profile_str,
                &pin.project_id,
                &pin.source_id,
                pin.source_order,
                &pin.sha256,
                &pin.media_type,
                pin.byte_len,
                &pin.storage_rel_path,
                vol,
                idx_hi,
                idx_lo,
                &now,
            ],
        )
        .map_err(|e| SourceResolutionError::Internal(format!("insert run_evidence: {e}")))?;

        tx.commit()
            .map_err(|e| SourceResolutionError::Internal(format!("commit pin tx: {e}")))?;

        Ok(PinnedEvidenceRecord {
            run_id: pin.run_id,
            ref_id: pin.ref_id,
            profile_id: self.inner.profile_id,
            project_id: pin.project_id,
            source_id: Some(pin.source_id),
            source_order: Some(pin.source_order),
            kind: "source_snapshot".into(),
            sha256: pin.sha256,
            media_type: pin.media_type,
            byte_len: pin.byte_len,
            storage_rel_path: pin.storage_rel_path,
            file_identity: pin.file_identity,
            created_at: now,
        })
    }

    /// Lists all pinned evidence records for a run, ordered by `source_order` then `created_at`.
    pub fn list_run_evidence(&self, run_id: Uuid) -> Result<Vec<PinnedEvidenceRecord>, RunError> {
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(RunError::ServiceDraining);
        }
        let mut guard = self
            .inner
            .conn
            .lock()
            .map_err(|_| RunError::Internal("state store mutex poisoned".into()))?;
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(RunError::ServiceDraining);
        }
        let conn = guard.as_mut().ok_or(RunError::ServiceDraining)?;
        let profile_str = self.inner.profile_id.to_string();
        let run_id_str = run_id.to_string();

        run_read_tx(conn, &self.inner.closed, |tx| {
            let mut stmt = tx
                .prepare(
                    "SELECT run_id, ref_id, profile_id, project_id, source_id, source_order,
                            kind, sha256, media_type, byte_len, storage_rel_path,
                            volume_serial, file_index_high, file_index_low, created_at
                     FROM run_evidence
                     WHERE run_id = ?1 AND profile_id = ?2
                     ORDER BY COALESCE(source_order, 9999) ASC, created_at ASC, ref_id ASC",
                )
                .map_err(|e| RunError::Internal(format!("prepare list_run_evidence: {e}")))?;
            let rows = stmt
                .query_map(params![&run_id_str, &profile_str], map_evidence_row)
                .map_err(|e| RunError::Internal(format!("query list_run_evidence: {e}")))?;
            let mut out = Vec::new();
            for item in rows {
                out.push(item.map_err(|e| RunError::Internal(format!("read evidence row: {e}")))??);
            }
            Ok(out)
        })
    }

    /// Looks up one pinned evidence record by `(run_id, ref_id)`.
    pub fn get_run_evidence_record(
        &self,
        run_id: Uuid,
        ref_id: Uuid,
    ) -> Result<PinnedEvidenceRecord, RunError> {
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(RunError::ServiceDraining);
        }
        let mut guard = self
            .inner
            .conn
            .lock()
            .map_err(|_| RunError::Internal("state store mutex poisoned".into()))?;
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(RunError::ServiceDraining);
        }
        let conn = guard.as_mut().ok_or(RunError::ServiceDraining)?;
        let profile_str = self.inner.profile_id.to_string();
        let run_id_str = run_id.to_string();
        let ref_id_str = ref_id.to_string();

        run_read_tx(conn, &self.inner.closed, |tx| {
            let row = tx
                .query_row(
                    "SELECT run_id, ref_id, profile_id, project_id, source_id, source_order,
                            kind, sha256, media_type, byte_len, storage_rel_path,
                            volume_serial, file_index_high, file_index_low, created_at
                     FROM run_evidence
                     WHERE run_id = ?1 AND ref_id = ?2 AND profile_id = ?3",
                    params![&run_id_str, &ref_id_str, &profile_str],
                    map_evidence_row,
                )
                .optional()
                .map_err(|e| RunError::Internal(format!("query get_run_evidence_record: {e}")))?;
            match row {
                Some(Ok(rec)) => Ok(rec),
                Some(Err(err)) => Err(err),
                None => Err(RunError::NotFound(format!(
                    "evidence not found: {run_id}/{ref_id}"
                ))),
            }
        })
    }

    /// Lists queued or resumed-running runs eligible for the service-owned execution worker.
    /// Metadata-only C2 fixture projects (where `scope_root IS NULL` and all submitted sources
    /// have `source_path IS NULL`) are intentionally excluded so C2 manual-transition tests
    /// continue to control their runs deterministically.
    pub fn list_executable_runs(&self) -> Result<Vec<Uuid>, RunError> {
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(RunError::ServiceDraining);
        }
        let mut guard = self
            .inner
            .conn
            .lock()
            .map_err(|_| RunError::Internal("state store mutex poisoned".into()))?;
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(RunError::ServiceDraining);
        }
        let conn = guard.as_mut().ok_or(RunError::ServiceDraining)?;
        let profile_str = self.inner.profile_id.to_string();

        run_read_tx(conn, &self.inner.closed, |tx| {
            let mut stmt = tx
                .prepare(
                    "SELECT r.run_id, t.project_id, t.source_ids_json, fp.scope_root
                     FROM runs r
                     JOIN tasks t ON t.task_id = r.task_id
                     LEFT JOIN fixture_projects fp
                       ON fp.profile_id = r.profile_id AND fp.project_id = t.project_id
                     WHERE r.profile_id = ?1
                       AND r.state IN ('queued', 'running')
                     ORDER BY r.created_at ASC, r.run_id ASC",
                )
                .map_err(|e| RunError::Internal(format!("prepare list_executable_runs: {e}")))?;
            let rows = stmt
                .query_map(params![&profile_str], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, Option<String>>(3)?,
                    ))
                })
                .map_err(|e| RunError::Internal(format!("query list_executable_runs: {e}")))?;
            let mut candidates = Vec::new();
            for item in rows {
                candidates.push(
                    item.map_err(|e| RunError::Internal(format!("read executable run: {e}")))?,
                );
            }
            drop(stmt);

            let mut out = Vec::new();
            for (run_id_str, project_id, source_ids_json, scope_root) in candidates {
                let mut runnable = scope_root.as_deref().is_some_and(|s| !s.is_empty());
                if !runnable {
                    let source_ids: Vec<String> =
                        serde_json::from_str(&source_ids_json).unwrap_or_default();
                    for sid in &source_ids {
                        let has_path: Option<Option<String>> = tx
                            .query_row(
                                "SELECT source_path FROM fixture_sources
                                 WHERE profile_id = ?1 AND project_id = ?2 AND source_id = ?3",
                                params![&profile_str, &project_id, sid],
                                |r| r.get(0),
                            )
                            .optional()
                            .map_err(|e| {
                                RunError::Internal(format!("check source_path for runnable: {e}"))
                            })?;
                        if matches!(has_path, Some(Some(ref p)) if !p.is_empty()) {
                            runnable = true;
                            break;
                        }
                    }
                }
                if runnable {
                    let run_id = Uuid::parse_str(&run_id_str)
                        .map_err(|e| RunError::Internal(format!("corrupt run_id: {e}")))?;
                    out.push(run_id);
                }
            }
            Ok(out)
        })
    }

    /// Loads execution context for one run (task metadata, current state, resolved decision option,
    /// and any already-pinned evidence).
    pub fn load_run_execution_context(
        &self,
        run_id: Uuid,
    ) -> Result<RunExecutionContext, RunError> {
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(RunError::ServiceDraining);
        }
        let mut guard = self
            .inner
            .conn
            .lock()
            .map_err(|_| RunError::Internal("state store mutex poisoned".into()))?;
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(RunError::ServiceDraining);
        }
        let conn = guard.as_mut().ok_or(RunError::ServiceDraining)?;
        let profile_str = self.inner.profile_id.to_string();
        let run_id_str = run_id.to_string();

        run_read_tx(conn, &self.inner.closed, |tx| {
            let row: Option<(String, String, String, String, String, i64)> = tx
                .query_row(
                    "SELECT r.task_id, t.project_id, t.goal, t.source_ids_json, r.state, r.cancel_requested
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
                        ))
                    },
                )
                .optional()
                .map_err(|e| RunError::Internal(format!("query run execution context: {e}")))?;
            let Some((task_id_str, project_id, goal, source_ids_json, state_str, cancel_int)) = row
            else {
                return Err(RunError::NotFound(format!("run not found: {run_id}")));
            };
            let task_id = Uuid::parse_str(&task_id_str)
                .map_err(|e| RunError::Internal(format!("corrupt task_id: {e}")))?;
            let submitted_source_ids: Vec<String> = serde_json::from_str(&source_ids_json)
                .map_err(|e| RunError::Internal(format!("corrupt source_ids_json: {e}")))?;
            let state = RunState::parse(&state_str)
                .ok_or_else(|| RunError::Internal(format!("corrupt state: {state_str}")))?;

            let selected_option_id: Option<String> = tx
                .query_row(
                    "SELECT selected_option_id FROM run_decisions
                     WHERE run_id = ?1 AND profile_id = ?2 AND status = 'selected'
                     ORDER BY created_at DESC LIMIT 1",
                    params![&run_id_str, &profile_str],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|e| RunError::Internal(format!("query selected decision: {e}")))?
                .flatten();

            let mut stmt = tx
                .prepare(
                    "SELECT run_id, ref_id, profile_id, project_id, source_id, source_order,
                            kind, sha256, media_type, byte_len, storage_rel_path,
                            volume_serial, file_index_high, file_index_low, created_at
                     FROM run_evidence
                     WHERE run_id = ?1 AND profile_id = ?2
                     ORDER BY COALESCE(source_order, 9999) ASC, created_at ASC, ref_id ASC",
                )
                .map_err(|e| RunError::Internal(format!("prepare context evidence: {e}")))?;
            let rows = stmt
                .query_map(params![&run_id_str, &profile_str], map_evidence_row)
                .map_err(|e| RunError::Internal(format!("query context evidence: {e}")))?;
            let mut pinned_evidence = Vec::new();
            for item in rows {
                pinned_evidence.push(
                    item.map_err(|e| RunError::Internal(format!("read context evidence: {e}")))??,
                );
            }

            Ok(RunExecutionContext {
                run_id,
                task_id,
                project_id,
                goal,
                submitted_source_ids,
                state,
                cancel_requested: cancel_int != 0,
                selected_option_id,
                pinned_evidence,
            })
        })
    }

    /// Lists currently eligible registered source IDs for a missing-source decision under
    /// `(profile_id, project_id)`, excluding `exclude_source_id`, in deterministic order.
    pub fn list_eligible_decision_options(
        &self,
        project_id: &str,
        exclude_source_id: &str,
    ) -> Result<Vec<String>, RunError> {
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(RunError::ServiceDraining);
        }
        let mut guard = self
            .inner
            .conn
            .lock()
            .map_err(|_| RunError::Internal("state store mutex poisoned".into()))?;
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(RunError::ServiceDraining);
        }
        let conn = guard.as_mut().ok_or(RunError::ServiceDraining)?;
        let profile_str = self.inner.profile_id.to_string();

        run_read_tx(conn, &self.inner.closed, |tx| {
            if query_project_grant(tx, &profile_str, project_id)? != GrantStatus::Active {
                return Ok(Vec::new());
            }
            let mut stmt = tx
                .prepare(
                    "SELECT source_id FROM fixture_sources
                     WHERE profile_id = ?1 AND project_id = ?2
                       AND grant_active = 1
                       AND source_path IS NOT NULL AND source_path != ''
                       AND source_id != ?3
                     ORDER BY source_id ASC",
                )
                .map_err(|e| RunError::Internal(format!("prepare eligible options: {e}")))?;
            let rows = stmt
                .query_map(params![&profile_str, project_id, exclude_source_id], |r| {
                    r.get::<_, String>(0)
                })
                .map_err(|e| RunError::Internal(format!("query eligible options: {e}")))?;
            let mut out = Vec::new();
            for item in rows {
                out.push(
                    item.map_err(|e| RunError::Internal(format!("read eligible option: {e}")))?,
                );
            }
            Ok(out)
        })
    }

    /// Atomically opens a `select_source` decision for a `running` run, transitioning it to
    /// `waiting_for_input` and appending a `decision_requested` event.
    pub fn open_source_decision(
        &self,
        run_id: Uuid,
        option_ids: Vec<String>,
        ttl: ChronoDuration,
    ) -> Result<DecisionPrompt, RunError> {
        if option_ids.is_empty() {
            return Err(RunError::InvalidRequest(
                "decision requires at least one option_id".into(),
            ));
        }
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(RunError::ServiceDraining);
        }
        let mut guard = self
            .inner
            .conn
            .lock()
            .map_err(|_| RunError::Internal("state store mutex poisoned".into()))?;
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(RunError::ServiceDraining);
        }
        let conn = guard.as_mut().ok_or(RunError::ServiceDraining)?;
        let profile_str = self.inner.profile_id.to_string();
        let run_id_str = run_id.to_string();
        let now_dt = self.inner.clock.now();
        let now_str = now_dt.to_rfc3339_opts(SecondsFormat::Secs, true);
        let expires_str = (now_dt + ttl).to_rfc3339_opts(SecondsFormat::Secs, true);

        let prompt = run_immediate_run_tx(conn, &self.inner.closed, |tx| {
            let current = read_snapshot_in_tx(tx, &profile_str, &run_id_str)?;
            if current.cancel_requested {
                return Err(RunError::InvalidRequest("run cancel requested".into()));
            }
            let decision_id = Uuid::new_v4();
            let prompt = DecisionPrompt {
                decision_id,
                run_id,
                kind: "select_source".into(),
                option_ids: option_ids.clone(),
                expires_at: expires_str.clone(),
            };
            validate_state_transition(
                current.state,
                RunState::WaitingForInput,
                Some(&prompt),
                None,
            )?;

            let option_ids_json = serde_json::to_string(&option_ids)
                .map_err(|e| RunError::Internal(format!("encode option_ids: {e}")))?;
            let decision_json = serde_json::to_string(&prompt)
                .map_err(|e| RunError::Internal(format!("encode decision_json: {e}")))?;
            let next_seq = current.cursor_seq + 1;
            let event = build_event(
                run_id,
                next_seq,
                EventKind::DecisionRequested,
                RunState::WaitingForInput,
                now_str.clone(),
            );

            tx.execute(
                "INSERT INTO run_decisions (
                     decision_id, run_id, profile_id, kind, option_ids_json,
                     expires_at, status, selected_option_id, response_action, resolved_at, created_at
                 )
                 VALUES (?1, ?2, ?3, 'select_source', ?4, ?5, 'open', NULL, NULL, NULL, ?6)",
                params![
                    decision_id.to_string(),
                    &run_id_str,
                    &profile_str,
                    &option_ids_json,
                    &expires_str,
                    &now_str,
                ],
            )
            .map_err(|e| RunError::Internal(format!("insert run_decisions: {e}")))?;

            tx.execute(
                "UPDATE runs
                 SET state = 'waiting_for_input', cursor_seq = ?1, decision_json = ?2, updated_at = ?3
                 WHERE run_id = ?4 AND profile_id = ?5",
                params![next_seq, &decision_json, &now_str, &run_id_str, &profile_str],
            )
            .map_err(|e| RunError::Internal(format!("update run waiting_for_input: {e}")))?;

            tx.execute(
                "INSERT INTO run_events (run_id, seq, event_type, state, occurred_at, payload_json)
                 VALUES (?1, ?2, ?3, ?4, ?5, '{}')",
                params![
                    &run_id_str,
                    event.seq,
                    &event.event_type,
                    event.state.as_str(),
                    &event.occurred_at,
                ],
            )
            .map_err(|e| RunError::Internal(format!("insert decision_requested event: {e}")))?;

            Ok(prompt)
        })?;

        self.inner.event_notify.notify_waiters();
        Ok(prompt)
    }

    /// Handles `POST /v1/runs/{run_id}/decisions/{decision_id}` atomically:
    /// - Identical replay of an accepted decision returns its recorded receipt (`replayed: true`).
    /// - A changed response returns `DecisionConflict` (409).
    /// - A closed/expired decision returns `DecisionClosed` (409).
    /// - First valid selection rechecks current project and selected source grants, persists the
    ///   receipt, transitions `waiting_for_input -> running`, and emits `decision_resolved`.
    /// - First valid denial persists the receipt, settles `failed` with `decision_denied`, and
    ///   emits `settled`.
    pub fn respond_to_decision(
        &self,
        caller: CallerContext,
        run_id: Uuid,
        decision_id: Uuid,
        response: &ValidatedDecisionResponse,
    ) -> Result<(DecisionReceipt, bool), RunError> {
        check_caller_history_access(&caller, self.inner.profile_id)?;
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(RunError::ServiceDraining);
        }
        let mut guard = self
            .inner
            .conn
            .lock()
            .map_err(|_| RunError::Internal("state store mutex poisoned".into()))?;
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(RunError::ServiceDraining);
        }
        let conn = guard.as_mut().ok_or(RunError::ServiceDraining)?;
        let profile_str = self.inner.profile_id.to_string();
        let run_id_str = run_id.to_string();
        let decision_id_str = decision_id.to_string();
        let now_dt = self.inner.clock.now();
        let now_str = now_dt.to_rfc3339_opts(SecondsFormat::Secs, true);

        enum TxDecisionOutcome {
            Receipt(DecisionReceipt, bool, bool), // (receipt, should_resume, notify_events)
            ExpiredClosed,
            Closed,
        }

        let outcome = run_immediate_run_tx(conn, &self.inner.closed, |tx| {
            #[allow(clippy::type_complexity)]
            let row: Option<(String, String, String, Option<String>, Option<String>)> = tx
                .query_row(
                    "SELECT option_ids_json, expires_at, status, selected_option_id, response_action
                     FROM run_decisions
                     WHERE decision_id = ?1 AND run_id = ?2 AND profile_id = ?3",
                    params![&decision_id_str, &run_id_str, &profile_str],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )
                .optional()
                .map_err(|e| RunError::Internal(format!("query run_decisions: {e}")))?;

            let Some((option_ids_json, expires_at_str, status, selected_opt, resp_action)) = row
            else {
                return Err(RunError::NotFound(format!(
                    "decision not found: {run_id}/{decision_id}"
                )));
            };

            // 1. Replay or conflict for already-answered decisions.
            match status.as_str() {
                "selected" => {
                    let is_same = matches!(
                        (response, selected_opt.as_deref()),
                        (ValidatedDecisionResponse::Select(opt), Some(prev)) if opt == prev
                    );
                    if is_same {
                        return Ok(TxDecisionOutcome::Receipt(
                            DecisionReceipt {
                                decision_id,
                                run_id,
                                action: resp_action.unwrap_or_else(|| "select".into()),
                                replayed: true,
                            },
                            false,
                            false,
                        ));
                    }
                    return Err(RunError::DecisionConflict(
                        "decision already resolved with a different response".into(),
                    ));
                }
                "denied" => {
                    if matches!(response, ValidatedDecisionResponse::Deny) {
                        return Ok(TxDecisionOutcome::Receipt(
                            DecisionReceipt {
                                decision_id,
                                run_id,
                                action: resp_action.unwrap_or_else(|| "deny".into()),
                                replayed: true,
                            },
                            false,
                            false,
                        ));
                    }
                    return Err(RunError::DecisionConflict(
                        "decision already resolved as denied".into(),
                    ));
                }
                "expired" | "closed" => {
                    return Ok(TxDecisionOutcome::Closed);
                }
                "open" => {}
                other => {
                    return Err(RunError::Internal(format!(
                        "corrupt decision status: {other}"
                    )));
                }
            }

            // 2. Open decision: check run state, cancel_requested, and expiry.
            let current = read_snapshot_in_tx(tx, &profile_str, &run_id_str)?;
            if current.state != RunState::WaitingForInput || current.cancel_requested {
                tx.execute(
                    "UPDATE run_decisions SET status = 'closed', resolved_at = ?1
                     WHERE decision_id = ?2",
                    params![&now_str, &decision_id_str],
                )
                .map_err(|e| RunError::Internal(format!("close decision: {e}")))?;
                return Ok(TxDecisionOutcome::Closed);
            }

            let expired = DateTime::parse_from_rfc3339(&expires_at_str)
                .map(|dt| dt.with_timezone(&Utc) <= now_dt)
                .unwrap_or(true);
            if expired {
                let evidence = read_run_evidence_refs_in_tx(tx, &profile_str, &run_id_str)?;
                let expired_outcome = Outcome {
                    state: TerminalOutcomeState::Failed,
                    reason: Some("decision_expired".into()),
                    checks: Vec::new(),
                    report: None,
                    evidence,
                    reconciliation_required: false,
                    extra: Default::default(),
                };
                let outcome_json = serde_json::to_string(&expired_outcome)
                    .map_err(|e| RunError::Internal(format!("encode expired outcome: {e}")))?;
                let next_seq = current.cursor_seq + 1;
                let event = build_event(
                    run_id,
                    next_seq,
                    EventKind::Settled,
                    RunState::Failed,
                    now_str.clone(),
                );
                tx.execute(
                    "UPDATE run_decisions SET status = 'expired', resolved_at = ?1
                     WHERE decision_id = ?2",
                    params![&now_str, &decision_id_str],
                )
                .map_err(|e| RunError::Internal(format!("expire decision: {e}")))?;
                tx.execute(
                    "UPDATE runs
                     SET state = 'failed', cursor_seq = ?1, decision_json = NULL,
                         outcome_json = ?2, updated_at = ?3
                     WHERE run_id = ?4 AND profile_id = ?5",
                    params![next_seq, &outcome_json, &now_str, &run_id_str, &profile_str],
                )
                .map_err(|e| RunError::Internal(format!("settle expired run: {e}")))?;
                tx.execute(
                    "INSERT INTO run_events (run_id, seq, event_type, state, occurred_at, payload_json)
                     VALUES (?1, ?2, ?3, ?4, ?5, '{}')",
                    params![
                        &run_id_str,
                        event.seq,
                        &event.event_type,
                        event.state.as_str(),
                        &event.occurred_at,
                    ],
                )
                .map_err(|e| RunError::Internal(format!("insert expired event: {e}")))?;
                return Ok(TxDecisionOutcome::ExpiredClosed);
            }

            // 3. Apply valid response atomically.
            match response {
                ValidatedDecisionResponse::Select(option_id) => {
                    let permitted: Vec<String> = serde_json::from_str(&option_ids_json)
                        .map_err(|e| RunError::Internal(format!("decode option_ids: {e}")))?;
                    if !permitted.iter().any(|p| p == option_id) {
                        return Err(RunError::InvalidRequest(format!(
                            "option_id '{option_id}' is not permitted for decision {decision_id}"
                        )));
                    }
                    // Recheck current project and selected source grants inside state owner tx.
                    let project_id: String = tx
                        .query_row(
                            "SELECT project_id FROM tasks WHERE task_id = ?1 AND profile_id = ?2",
                            params![current.task_id.to_string(), &profile_str],
                            |r| r.get(0),
                        )
                        .map_err(|e| RunError::Internal(format!("query task project: {e}")))?;
                    if query_project_grant(tx, &profile_str, &project_id)? != GrantStatus::Active {
                        return Err(RunError::GrantRevoked(format!(
                            "project grant revoked: {project_id}"
                        )));
                    }
                    if query_source_grant(tx, &profile_str, &project_id, option_id)?
                        != GrantStatus::Active
                    {
                        return Err(RunError::GrantRevoked(format!(
                            "selected source grant revoked: {project_id}/{option_id}"
                        )));
                    }

                    let next_seq = current.cursor_seq + 1;
                    let event = build_event(
                        run_id,
                        next_seq,
                        EventKind::DecisionResolved,
                        RunState::Running,
                        now_str.clone(),
                    );
                    tx.execute(
                        "UPDATE run_decisions
                         SET status = 'selected', selected_option_id = ?1,
                             response_action = 'select', resolved_at = ?2
                         WHERE decision_id = ?3",
                        params![option_id, &now_str, &decision_id_str],
                    )
                    .map_err(|e| RunError::Internal(format!("update selected decision: {e}")))?;
                    tx.execute(
                        "UPDATE runs
                         SET state = 'running', cursor_seq = ?1, decision_json = NULL, updated_at = ?2
                         WHERE run_id = ?3 AND profile_id = ?4",
                        params![next_seq, &now_str, &run_id_str, &profile_str],
                    )
                    .map_err(|e| RunError::Internal(format!("resume run after decision: {e}")))?;
                    tx.execute(
                        "INSERT INTO run_events (run_id, seq, event_type, state, occurred_at, payload_json)
                         VALUES (?1, ?2, ?3, ?4, ?5, '{}')",
                        params![
                            &run_id_str,
                            event.seq,
                            &event.event_type,
                            event.state.as_str(),
                            &event.occurred_at,
                        ],
                    )
                    .map_err(|e| RunError::Internal(format!("insert decision_resolved event: {e}")))?;

                    Ok(TxDecisionOutcome::Receipt(
                        DecisionReceipt {
                            decision_id,
                            run_id,
                            action: "select".into(),
                            replayed: false,
                        },
                        true,
                        true,
                    ))
                }
                ValidatedDecisionResponse::Deny => {
                    let evidence = read_run_evidence_refs_in_tx(tx, &profile_str, &run_id_str)?;
                    let denied_outcome = Outcome {
                        state: TerminalOutcomeState::Failed,
                        reason: Some("decision_denied".into()),
                        checks: Vec::new(),
                        report: None,
                        evidence,
                        reconciliation_required: false,
                        extra: Default::default(),
                    };
                    let outcome_json = serde_json::to_string(&denied_outcome)
                        .map_err(|e| RunError::Internal(format!("encode denied outcome: {e}")))?;
                    let next_seq = current.cursor_seq + 1;
                    let event = build_event(
                        run_id,
                        next_seq,
                        EventKind::Settled,
                        RunState::Failed,
                        now_str.clone(),
                    );
                    tx.execute(
                        "UPDATE run_decisions
                         SET status = 'denied', response_action = 'deny', resolved_at = ?1
                         WHERE decision_id = ?2",
                        params![&now_str, &decision_id_str],
                    )
                    .map_err(|e| RunError::Internal(format!("update denied decision: {e}")))?;
                    tx.execute(
                        "UPDATE runs
                         SET state = 'failed', cursor_seq = ?1, decision_json = NULL,
                             outcome_json = ?2, updated_at = ?3
                         WHERE run_id = ?4 AND profile_id = ?5",
                        params![next_seq, &outcome_json, &now_str, &run_id_str, &profile_str],
                    )
                    .map_err(|e| RunError::Internal(format!("settle denied run: {e}")))?;
                    tx.execute(
                        "INSERT INTO run_events (run_id, seq, event_type, state, occurred_at, payload_json)
                         VALUES (?1, ?2, ?3, ?4, ?5, '{}')",
                        params![
                            &run_id_str,
                            event.seq,
                            &event.event_type,
                            event.state.as_str(),
                            &event.occurred_at,
                        ],
                    )
                    .map_err(|e| RunError::Internal(format!("insert denied settled event: {e}")))?;

                    Ok(TxDecisionOutcome::Receipt(
                        DecisionReceipt {
                            decision_id,
                            run_id,
                            action: "deny".into(),
                            replayed: false,
                        },
                        false,
                        true,
                    ))
                }
            }
        })?;

        match outcome {
            TxDecisionOutcome::Receipt(receipt, should_resume, notify) => {
                if notify {
                    self.inner.event_notify.notify_waiters();
                }
                Ok((receipt, should_resume))
            }
            TxDecisionOutcome::ExpiredClosed => {
                self.inner.event_notify.notify_waiters();
                Err(RunError::DecisionClosed(
                    "decision expired before response".into(),
                ))
            }
            TxDecisionOutcome::Closed => Err(RunError::DecisionClosed(
                "decision is already closed".into(),
            )),
        }
    }

    /// Checks all open `waiting_for_input` runs against `clock.now()` and settles expired ones
    /// atomically as `failed` with `decision_expired`.
    pub fn expire_open_decisions(&self) -> Result<usize, RunError> {
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(RunError::ServiceDraining);
        }
        let mut guard = self
            .inner
            .conn
            .lock()
            .map_err(|_| RunError::Internal("state store mutex poisoned".into()))?;
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(RunError::ServiceDraining);
        }
        let conn = guard.as_mut().ok_or(RunError::ServiceDraining)?;
        let profile_str = self.inner.profile_id.to_string();
        let now_dt = self.inner.clock.now();
        let now_str = now_dt.to_rfc3339_opts(SecondsFormat::Secs, true);

        let expired_count = run_immediate_run_tx(conn, &self.inner.closed, |tx| {
            let mut stmt = tx
                .prepare(
                    "SELECT d.decision_id, d.run_id, d.expires_at
                     FROM run_decisions d
                     JOIN runs r ON r.run_id = d.run_id
                     WHERE d.profile_id = ?1 AND d.status = 'open' AND r.state = 'waiting_for_input'",
                )
                .map_err(|e| RunError::Internal(format!("prepare expire query: {e}")))?;
            let open_rows: Vec<(String, String, String)> = stmt
                .query_map(params![&profile_str], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                })
                .map_err(|e| RunError::Internal(format!("query open decisions: {e}")))?
                .collect::<std::result::Result<Vec<_>, _>>()
                .map_err(|e| RunError::Internal(format!("collect open decisions: {e}")))?;
            drop(stmt);

            let mut count = 0usize;
            for (decision_id_str, run_id_str, expires_at_str) in open_rows {
                let is_expired = DateTime::parse_from_rfc3339(&expires_at_str)
                    .map(|dt| dt.with_timezone(&Utc) <= now_dt)
                    .unwrap_or(true);
                if !is_expired {
                    continue;
                }
                let snap = read_snapshot_in_tx(tx, &profile_str, &run_id_str)?;
                if snap.state != RunState::WaitingForInput {
                    continue;
                }
                let evidence = read_run_evidence_refs_in_tx(tx, &profile_str, &run_id_str)?;
                let outcome = Outcome {
                    state: TerminalOutcomeState::Failed,
                    reason: Some("decision_expired".into()),
                    checks: Vec::new(),
                    report: None,
                    evidence,
                    reconciliation_required: false,
                    extra: Default::default(),
                };
                let outcome_json = serde_json::to_string(&outcome)
                    .map_err(|e| RunError::Internal(format!("encode expired outcome: {e}")))?;
                let next_seq = snap.cursor_seq + 1;
                let event = build_event(
                    snap.run_id,
                    next_seq,
                    EventKind::Settled,
                    RunState::Failed,
                    now_str.clone(),
                );
                tx.execute(
                    "UPDATE run_decisions SET status = 'expired', resolved_at = ?1
                     WHERE decision_id = ?2",
                    params![&now_str, &decision_id_str],
                )
                .map_err(|e| RunError::Internal(format!("mark decision expired: {e}")))?;
                tx.execute(
                    "UPDATE runs
                     SET state = 'failed', cursor_seq = ?1, decision_json = NULL,
                         outcome_json = ?2, updated_at = ?3
                     WHERE run_id = ?4 AND profile_id = ?5",
                    params![next_seq, &outcome_json, &now_str, &run_id_str, &profile_str],
                )
                .map_err(|e| RunError::Internal(format!("settle expired run: {e}")))?;
                tx.execute(
                    "INSERT INTO run_events (run_id, seq, event_type, state, occurred_at, payload_json)
                     VALUES (?1, ?2, ?3, ?4, ?5, '{}')",
                    params![
                        &run_id_str,
                        event.seq,
                        &event.event_type,
                        event.state.as_str(),
                        &event.occurred_at,
                    ],
                )
                .map_err(|e| RunError::Internal(format!("insert expired event: {e}")))?;
                count += 1;
            }
            Ok(count)
        })?;

        if expired_count > 0 {
            self.inner.event_notify.notify_waiters();
        }
        Ok(expired_count)
    }

    /// Post-run `verifying` cutoff: Stop and authority revocation take precedence over a boundary
    /// `check_failed` in one writer transaction.
    pub fn settle_verifying_outcome(
        &self,
        run_id: Uuid,
        boundary_failed: bool,
        boundary_checks: Vec<Check>,
    ) -> Result<Snapshot, RunError> {
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(RunError::ServiceDraining);
        }
        let mut guard = self
            .inner
            .conn
            .lock()
            .map_err(|_| RunError::Internal("state store mutex poisoned".into()))?;
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(RunError::ServiceDraining);
        }
        let conn = guard.as_mut().ok_or(RunError::ServiceDraining)?;
        let profile_str = self.inner.profile_id.to_string();
        let run_id_str = run_id.to_string();
        let now_str = self
            .inner
            .clock
            .now()
            .to_rfc3339_opts(SecondsFormat::Secs, true);
        let (snap, changed) = run_immediate_run_tx(conn, &self.inner.closed, |tx| {
            crate::store::exec::settle_verifying_cutoff_in_tx(
                tx,
                &profile_str,
                &run_id_str,
                boundary_failed,
                boundary_checks.clone(),
                &now_str,
            )
        })?;
        if changed {
            self.inner.event_notify.notify_waiters();
        }
        Ok(snap)
    }

    /// Settles a nonterminal run as `failed` or `cancelled`, automatically attaching any
    /// pinned evidence refs recorded for the run.
    pub fn settle_run_terminal(
        &self,
        run_id: Uuid,
        target_state: RunState,
        reason: &str,
        checks: Vec<Check>,
    ) -> Result<Snapshot, RunError> {
        if !matches!(target_state, RunState::Failed | RunState::Cancelled) {
            return Err(RunError::InvalidRequest(
                "settle_run_terminal supports only failed or cancelled".into(),
            ));
        }
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(RunError::ServiceDraining);
        }
        let mut guard = self
            .inner
            .conn
            .lock()
            .map_err(|_| RunError::Internal("state store mutex poisoned".into()))?;
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(RunError::ServiceDraining);
        }
        let conn = guard.as_mut().ok_or(RunError::ServiceDraining)?;
        let profile_str = self.inner.profile_id.to_string();
        let run_id_str = run_id.to_string();
        let now_str = self
            .inner
            .clock
            .now()
            .to_rfc3339_opts(SecondsFormat::Secs, true);

        let (snap, changed) = run_immediate_run_tx(conn, &self.inner.closed, |tx| {
            let current = read_snapshot_in_tx(tx, &profile_str, &run_id_str)?;
            if current.state.is_terminal() {
                return Ok((current, false));
            }
            let evidence = read_run_evidence_refs_in_tx(tx, &profile_str, &run_id_str)?;
            let outcome_state = if target_state == RunState::Cancelled {
                TerminalOutcomeState::Cancelled
            } else {
                TerminalOutcomeState::Failed
            };
            let outcome = Outcome {
                state: outcome_state,
                reason: Some(reason.to_string()),
                checks: checks.clone(),
                report: None,
                evidence,
                reconciliation_required: false,
                extra: Default::default(),
            };
            let outcome_json = serde_json::to_string(&outcome)
                .map_err(|e| RunError::Internal(format!("encode terminal outcome: {e}")))?;
            let next_seq = current.cursor_seq + 1;
            let event = build_event(
                run_id,
                next_seq,
                EventKind::Settled,
                target_state,
                now_str.clone(),
            );
            tx.execute(
                "UPDATE runs
                 SET state = ?1, cursor_seq = ?2, decision_json = NULL,
                     outcome_json = ?3, updated_at = ?4
                 WHERE run_id = ?5 AND profile_id = ?6",
                params![
                    target_state.as_str(),
                    next_seq,
                    &outcome_json,
                    &now_str,
                    &run_id_str,
                    &profile_str,
                ],
            )
            .map_err(|e| RunError::Internal(format!("update settled run: {e}")))?;
            tx.execute(
                "INSERT INTO run_events (run_id, seq, event_type, state, occurred_at, payload_json)
                 VALUES (?1, ?2, ?3, ?4, ?5, '{}')",
                params![
                    &run_id_str,
                    event.seq,
                    &event.event_type,
                    event.state.as_str(),
                    &event.occurred_at,
                ],
            )
            .map_err(|e| RunError::Internal(format!("insert settled event: {e}")))?;
            let updated = read_snapshot_in_tx(tx, &profile_str, &run_id_str)?;
            Ok((updated, true))
        })?;

        if changed {
            self.inner.event_notify.notify_waiters();
        }
        Ok(snap)
    }

    /// Persists publication intent into `run_journal` BEFORE moving bytes to the internal
    /// artifact store (C3.3 step 1).
    #[allow(clippy::too_many_arguments)]
    pub fn record_publication_intent(
        &self,
        run_id: Uuid,
        target_ref_id: Uuid,
        target_rel_path: &str,
        expected_sha256: &str,
        checks: &[Check],
        evidence: &[EvidenceRef],
        selected_source_id: Option<&str>,
    ) -> Result<(), RunError> {
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(RunError::ServiceDraining);
        }
        let mut guard = self
            .inner
            .conn
            .lock()
            .map_err(|_| RunError::Internal("state store mutex poisoned".into()))?;
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(RunError::ServiceDraining);
        }
        let conn = guard.as_mut().ok_or(RunError::ServiceDraining)?;
        let profile_str = self.inner.profile_id.to_string();
        let run_id_str = run_id.to_string();
        let now = self
            .inner
            .clock
            .now()
            .to_rfc3339_opts(SecondsFormat::Secs, true);

        run_immediate_run_tx(conn, &self.inner.closed, |tx| {
            let current = read_snapshot_in_tx(tx, &profile_str, &run_id_str)?;
            if current.state != RunState::Verifying || current.cancel_requested {
                return Err(RunError::InvalidRequest(
                    "run is not in verifying state or cancel was requested".into(),
                ));
            }
            let report_ref = ArtifactRef {
                ref_id: target_ref_id,
                sha256: Some(expected_sha256.to_string()),
                kind: Some("report".into()),
            };
            let checks_json = serde_json::to_string(checks)
                .map_err(|e| RunError::Internal(format!("encode intent checks: {e}")))?;
            let evidence_json = serde_json::to_string(evidence)
                .map_err(|e| RunError::Internal(format!("encode intent evidence: {e}")))?;
            let report_json = serde_json::to_string(&report_ref)
                .map_err(|e| RunError::Internal(format!("encode intent report: {e}")))?;

            tx.execute(
                "INSERT INTO run_journal (
                     run_id, phase, target_id, expected_sha256, checks_json, evidence_json,
                     report_json, target_rel_path, selected_source_id, updated_at
                 )
                 VALUES (?1, 'intent_recorded', ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                 ON CONFLICT(run_id) DO UPDATE SET
                     phase = excluded.phase,
                     target_id = excluded.target_id,
                     expected_sha256 = excluded.expected_sha256,
                     checks_json = excluded.checks_json,
                     evidence_json = excluded.evidence_json,
                     report_json = excluded.report_json,
                     target_rel_path = excluded.target_rel_path,
                     selected_source_id = excluded.selected_source_id,
                     updated_at = excluded.updated_at",
                params![
                    &run_id_str,
                    target_ref_id.to_string(),
                    expected_sha256,
                    &checks_json,
                    &evidence_json,
                    &report_json,
                    target_rel_path,
                    selected_source_id,
                    &now,
                ],
            )
            .map_err(|e| RunError::Internal(format!("insert publication intent: {e}")))?;
            Ok(())
        })
    }

    /// Records proven Windows destination ownership identity in `run_journal` after no-replace
    /// publication succeeds (C3.3 step 2).
    pub fn record_published_ownership(
        &self,
        run_id: Uuid,
        identity: Option<WindowsFileIdentity>,
    ) -> Result<(), RunError> {
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(RunError::ServiceDraining);
        }
        let mut guard = self
            .inner
            .conn
            .lock()
            .map_err(|_| RunError::Internal("state store mutex poisoned".into()))?;
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(RunError::ServiceDraining);
        }
        let conn = guard.as_mut().ok_or(RunError::ServiceDraining)?;
        let run_id_str = run_id.to_string();
        let now = self
            .inner
            .clock
            .now()
            .to_rfc3339_opts(SecondsFormat::Secs, true);
        let (vol, hi, lo) = match identity {
            Some(id) => (
                Some(id.volume_serial as i64),
                Some(id.file_index_high as i64),
                Some(id.file_index_low as i64),
            ),
            None => (None, None, None),
        };

        run_immediate_run_tx(conn, &self.inner.closed, |tx| {
            tx.execute(
                "UPDATE run_journal
                 SET phase = 'published_owned',
                     target_volume_serial = ?1,
                     target_file_index_high = ?2,
                     target_file_index_low = ?3,
                     updated_at = ?4
                 WHERE run_id = ?5",
                params![vol, hi, lo, &now, &run_id_str],
            )
            .map_err(|e| RunError::Internal(format!("update published_owned journal: {e}")))?;
            Ok(())
        })
    }

    /// Marks publication as ambiguous in `run_journal` and settles the run as `interrupted`
    /// with `reconciliation_required = true` (leaving the target inaccessible).
    pub fn settle_publication_ambiguous(&self, run_id: Uuid) -> Result<Snapshot, RunError> {
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(RunError::ServiceDraining);
        }
        let mut guard = self
            .inner
            .conn
            .lock()
            .map_err(|_| RunError::Internal("state store mutex poisoned".into()))?;
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(RunError::ServiceDraining);
        }
        let conn = guard.as_mut().ok_or(RunError::ServiceDraining)?;
        let profile_str = self.inner.profile_id.to_string();
        let run_id_str = run_id.to_string();
        let now = self
            .inner
            .clock
            .now()
            .to_rfc3339_opts(SecondsFormat::Secs, true);

        let snap = run_immediate_run_tx(conn, &self.inner.closed, |tx| {
            let current = read_snapshot_in_tx(tx, &profile_str, &run_id_str)?;
            let journal = read_journal_in_tx(tx, &run_id_str)?;
            let evidence = if !journal.evidence.is_empty() {
                journal.evidence
            } else {
                read_run_evidence_refs_in_tx(tx, &profile_str, &run_id_str)?
            };
            let outcome = Outcome {
                state: TerminalOutcomeState::Interrupted,
                reason: Some("reconciliation_required".into()),
                checks: journal.checks,
                report: None,
                evidence,
                reconciliation_required: true,
                extra: Default::default(),
            };
            let outcome_json = serde_json::to_string(&outcome)
                .map_err(|e| RunError::Internal(format!("encode ambiguous outcome: {e}")))?;
            let next_seq = current.cursor_seq + 1;
            let event = build_event(
                run_id,
                next_seq,
                EventKind::Settled,
                RunState::Interrupted,
                now.clone(),
            );
            tx.execute(
                "UPDATE run_journal SET phase = 'ambiguous', updated_at = ?1 WHERE run_id = ?2",
                params![&now, &run_id_str],
            )
            .map_err(|e| RunError::Internal(format!("mark journal ambiguous: {e}")))?;
            tx.execute(
                "UPDATE runs
                 SET state = 'interrupted', cursor_seq = ?1, decision_json = NULL,
                     outcome_json = ?2, updated_at = ?3
                 WHERE run_id = ?4 AND profile_id = ?5",
                params![next_seq, &outcome_json, &now, &run_id_str, &profile_str],
            )
            .map_err(|e| RunError::Internal(format!("settle ambiguous run: {e}")))?;
            tx.execute(
                "INSERT INTO run_events (run_id, seq, event_type, state, occurred_at, payload_json)
                 VALUES (?1, ?2, ?3, ?4, ?5, '{}')",
                params![
                    &run_id_str,
                    event.seq,
                    &event.event_type,
                    event.state.as_str(),
                    &event.occurred_at,
                ],
            )
            .map_err(|e| RunError::Internal(format!("insert ambiguous event: {e}")))?;
            read_snapshot_in_tx(tx, &profile_str, &run_id_str)
        })?;

        self.inner.event_notify.notify_waiters();
        Ok(snap)
    }

    /// Final atomic commit cutoff (C3.3 step 3):
    /// In ONE `BEGIN IMMEDIATE` transaction, verifies:
    /// 1. Run is still `verifying`, journal is `published_owned` with matching target/digest.
    /// 2. If `cancel_requested` (Stop won): settles `cancelled` (`stop_requested`), NO report exposed!
    /// 3. If current project or any source grant (including decision-selected source) is revoked:
    ///    settles `failed` (`grant_revoked`), NO report exposed!
    /// 4. Otherwise: inserts `run_artifacts`, marks `run_journal.phase = 'receipt_committed'`,
    ///    settles `succeeded` with exact `ArtifactRef`, `checks`, `evidence`, and appends `settled`.
    #[allow(clippy::too_many_arguments)]
    pub fn commit_final_report_receipt(
        &self,
        run_id: Uuid,
        project_id: &str,
        target_ref_id: Uuid,
        target_rel_path: &str,
        expected_sha256: &str,
        byte_len: i64,
        identity: Option<WindowsFileIdentity>,
    ) -> Result<Snapshot, RunError> {
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(RunError::ServiceDraining);
        }
        let mut guard = self
            .inner
            .conn
            .lock()
            .map_err(|_| RunError::Internal("state store mutex poisoned".into()))?;
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(RunError::ServiceDraining);
        }
        let conn = guard.as_mut().ok_or(RunError::ServiceDraining)?;
        let profile_str = self.inner.profile_id.to_string();
        let run_id_str = run_id.to_string();
        let now = self
            .inner
            .clock
            .now()
            .to_rfc3339_opts(SecondsFormat::Secs, true);

        let (snap, _held_artifact) = run_immediate_run_tx(conn, &self.inner.closed, |tx| {
            let current = read_snapshot_in_tx(tx, &profile_str, &run_id_str)?;
            if current.state.is_terminal() {
                return Ok((current, None));
            }
            let journal = read_journal_in_tx(tx, &run_id_str)?;
            let evidence = if !journal.evidence.is_empty() {
                journal.evidence.clone()
            } else {
                read_run_evidence_refs_in_tx(tx, &profile_str, &run_id_str)?
            };

            // Cutoff check 1: Verified intent, stored journal ownership, AND live destination
            // attestation FIRST (an ambiguous effect requires reconciliation even if Stop was requested).
            let journal_matches = journal.effective_phase() == JournalPhase::PublishedOwned
                && journal.expected_sha256.as_deref() == Some(expected_sha256)
                && journal.target_id.as_deref() == Some(&target_ref_id.to_string());

            let attested = if journal_matches {
                match self.inner.data_root.as_deref() {
                    Some(root) => {
                        attest_owned_artifact(root, target_rel_path, identity, expected_sha256).ok()
                    }
                    None => None,
                }
            } else {
                None
            };

            let Some(attested) = attested else {
                // Destination proof lost before receipt commit: quarantine bytes (zero run_artifacts
                // rows), mark journal ambiguous, and settle interrupted(reconciliation_required=true).
                let outcome = Outcome {
                    state: TerminalOutcomeState::Interrupted,
                    reason: Some("reconciliation_required".into()),
                    checks: journal.checks,
                    report: None,
                    evidence,
                    reconciliation_required: true,
                    extra: Default::default(),
                };
                let outcome_json = serde_json::to_string(&outcome).map_err(|e| {
                    RunError::Internal(format!("encode ambiguous cutoff outcome: {e}"))
                })?;
                let next_seq = current.cursor_seq + 1;
                let event = build_event(
                    run_id,
                    next_seq,
                    EventKind::Settled,
                    RunState::Interrupted,
                    now.clone(),
                );
                tx.execute(
                    "UPDATE run_journal SET phase = 'ambiguous', updated_at = ?1 WHERE run_id = ?2",
                    params![&now, &run_id_str],
                )
                .map_err(|e| {
                    RunError::Internal(format!("mark journal ambiguous at cutoff: {e}"))
                })?;
                tx.execute(
                    "UPDATE runs
                     SET state = 'interrupted', cursor_seq = ?1, decision_json = NULL,
                         outcome_json = ?2, updated_at = ?3
                     WHERE run_id = ?4 AND profile_id = ?5",
                    params![next_seq, &outcome_json, &now, &run_id_str, &profile_str],
                )
                .map_err(|e| RunError::Internal(format!("settle ambiguous cutoff run: {e}")))?;
                tx.execute(
                    "INSERT INTO run_events (run_id, seq, event_type, state, occurred_at, payload_json)
                     VALUES (?1, ?2, ?3, ?4, ?5, '{}')",
                    params![
                        &run_id_str,
                        event.seq,
                        &event.event_type,
                        event.state.as_str(),
                        &event.occurred_at,
                    ],
                )
                .map_err(|e| RunError::Internal(format!("insert ambiguous cutoff event: {e}")))?;
                return Ok((read_snapshot_in_tx(tx, &profile_str, &run_id_str)?, None));
            };

            // Cutoff check 2: Stop won before receipt commit (ownership proven, blob stays quarantined).
            if current.cancel_requested {
                let outcome = Outcome {
                    state: TerminalOutcomeState::Cancelled,
                    reason: Some("stop_requested".into()),
                    checks: journal.checks,
                    report: None,
                    evidence,
                    reconciliation_required: false,
                    extra: Default::default(),
                };
                let outcome_json = serde_json::to_string(&outcome)
                    .map_err(|e| RunError::Internal(format!("encode stop-cutoff outcome: {e}")))?;
                let next_seq = current.cursor_seq + 1;
                let event = build_event(
                    run_id,
                    next_seq,
                    EventKind::Settled,
                    RunState::Cancelled,
                    now.clone(),
                );
                tx.execute(
                    "UPDATE runs
                     SET state = 'cancelled', cursor_seq = ?1, decision_json = NULL,
                         outcome_json = ?2, updated_at = ?3
                     WHERE run_id = ?4 AND profile_id = ?5",
                    params![next_seq, &outcome_json, &now, &run_id_str, &profile_str],
                )
                .map_err(|e| RunError::Internal(format!("settle stop-cutoff run: {e}")))?;
                tx.execute(
                    "INSERT INTO run_events (run_id, seq, event_type, state, occurred_at, payload_json)
                     VALUES (?1, ?2, ?3, ?4, ?5, '{}')",
                    params![
                        &run_id_str,
                        event.seq,
                        &event.event_type,
                        event.state.as_str(),
                        &event.occurred_at,
                    ],
                )
                .map_err(|e| RunError::Internal(format!("insert stop-cutoff event: {e}")))?;
                return Ok((read_snapshot_in_tx(tx, &profile_str, &run_id_str)?, None));
            }

            // Cutoff check 3: Current authority (project + all task sources + decision-selected source).
            let grants_active =
                check_run_grants_active_in_tx(tx, &profile_str, &current.task_id, &run_id_str)?;
            if !grants_active {
                let outcome = Outcome {
                    state: TerminalOutcomeState::Failed,
                    reason: Some("grant_revoked".into()),
                    checks: journal.checks,
                    report: None,
                    evidence,
                    reconciliation_required: false,
                    extra: Default::default(),
                };
                let outcome_json = serde_json::to_string(&outcome)
                    .map_err(|e| RunError::Internal(format!("encode grant-cutoff outcome: {e}")))?;
                let next_seq = current.cursor_seq + 1;
                let event = build_event(
                    run_id,
                    next_seq,
                    EventKind::Settled,
                    RunState::Failed,
                    now.clone(),
                );
                tx.execute(
                    "UPDATE runs
                     SET state = 'failed', cursor_seq = ?1, decision_json = NULL,
                         outcome_json = ?2, updated_at = ?3
                     WHERE run_id = ?4 AND profile_id = ?5",
                    params![next_seq, &outcome_json, &now, &run_id_str, &profile_str],
                )
                .map_err(|e| RunError::Internal(format!("settle grant-cutoff run: {e}")))?;
                tx.execute(
                    "INSERT INTO run_events (run_id, seq, event_type, state, occurred_at, payload_json)
                     VALUES (?1, ?2, ?3, ?4, ?5, '{}')",
                    params![
                        &run_id_str,
                        event.seq,
                        &event.event_type,
                        event.state.as_str(),
                        &event.occurred_at,
                    ],
                )
                .map_err(|e| RunError::Internal(format!("insert grant-cutoff event: {e}")))?;
                return Ok((read_snapshot_in_tx(tx, &profile_str, &run_id_str)?, None));
            }

            let report_ref = ArtifactRef {
                ref_id: target_ref_id,
                sha256: Some(expected_sha256.to_string()),
                kind: Some("report".into()),
            };
            let outcome = Outcome {
                state: TerminalOutcomeState::Succeeded,
                reason: None,
                checks: journal.checks,
                report: Some(report_ref),
                evidence,
                reconciliation_required: false,
                extra: Default::default(),
            };
            let outcome_json = serde_json::to_string(&outcome)
                .map_err(|e| RunError::Internal(format!("encode succeeded outcome: {e}")))?;
            let next_seq = current.cursor_seq + 1;
            let event = build_event(
                run_id,
                next_seq,
                EventKind::Settled,
                RunState::Succeeded,
                now.clone(),
            );
            let (vol, hi, lo) = match attested.identity {
                Some(id) => (
                    Some(id.volume_serial as i64),
                    Some(id.file_index_high as i64),
                    Some(id.file_index_low as i64),
                ),
                None => (None, None, None),
            };
            let _ = byte_len;

            tx.execute(
                "INSERT INTO run_artifacts (
                     run_id, ref_id, profile_id, project_id, kind, sha256,
                     media_type, byte_len, storage_rel_path,
                     volume_serial, file_index_high, file_index_low, created_at
                 )
                 VALUES (?1, ?2, ?3, ?4, 'report', ?5, 'text/markdown; charset=utf-8', ?6, ?7, ?8, ?9, ?10, ?11)",
                params![
                    &run_id_str,
                    target_ref_id.to_string(),
                    &profile_str,
                    project_id,
                    expected_sha256,
                    attested.byte_len,
                    target_rel_path,
                    vol,
                    hi,
                    lo,
                    &now,
                ],
            )
            .map_err(|e| RunError::Internal(format!("insert run_artifacts: {e}")))?;

            tx.execute(
                "UPDATE run_journal SET phase = 'receipt_committed', updated_at = ?1
                 WHERE run_id = ?2",
                params![&now, &run_id_str],
            )
            .map_err(|e| RunError::Internal(format!("commit journal receipt: {e}")))?;

            tx.execute(
                "UPDATE runs
                 SET state = 'succeeded', cursor_seq = ?1, decision_json = NULL,
                     outcome_json = ?2, updated_at = ?3
                 WHERE run_id = ?4 AND profile_id = ?5",
                params![next_seq, &outcome_json, &now, &run_id_str, &profile_str],
            )
            .map_err(|e| RunError::Internal(format!("settle succeeded run: {e}")))?;

            tx.execute(
                "INSERT INTO run_events (run_id, seq, event_type, state, occurred_at, payload_json)
                 VALUES (?1, ?2, ?3, ?4, ?5, '{}')",
                params![
                    &run_id_str,
                    event.seq,
                    &event.event_type,
                    event.state.as_str(),
                    &event.occurred_at,
                ],
            )
            .map_err(|e| RunError::Internal(format!("insert succeeded event: {e}")))?;

            Ok((
                read_snapshot_in_tx(tx, &profile_str, &run_id_str)?,
                Some(attested),
            ))
        })?;

        self.inner.event_notify.notify_waiters();
        Ok(snap)
    }

    /// Resolves a verified published artifact by `(run_id, ref_id)` after rechecking
    /// profile history access and current run authorization (project + all sources).
    pub fn get_authorized_artifact(
        &self,
        caller: CallerContext,
        run_id: Uuid,
        ref_id: Uuid,
    ) -> Result<StoredBlobRecord, RunError> {
        check_caller_history_access(&caller, self.inner.profile_id)?;
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(RunError::ServiceDraining);
        }
        let mut guard = self
            .inner
            .conn
            .lock()
            .map_err(|_| RunError::Internal("state store mutex poisoned".into()))?;
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(RunError::ServiceDraining);
        }
        let conn = guard.as_mut().ok_or(RunError::ServiceDraining)?;
        let profile_str = self.inner.profile_id.to_string();
        let run_id_str = run_id.to_string();
        let ref_id_str = ref_id.to_string();

        run_read_tx(conn, &self.inner.closed, |tx| {
            let row: Option<(String, String, String, String)> = tx
                .query_row(
                    "SELECT a.sha256, a.media_type, a.storage_rel_path, r.task_id
                     FROM run_artifacts a
                     JOIN runs r ON r.run_id = a.run_id
                     WHERE a.run_id = ?1 AND a.ref_id = ?2 AND a.profile_id = ?3",
                    params![&run_id_str, &ref_id_str, &profile_str],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()
                .map_err(|e| RunError::Internal(format!("query run_artifacts: {e}")))?;
            let Some((sha256, media_type, storage_rel_path, task_id_str)) = row else {
                return Err(RunError::NotFound(format!(
                    "artifact not found: {run_id}/{ref_id}"
                )));
            };
            let task_id = Uuid::parse_str(&task_id_str)
                .map_err(|e| RunError::Internal(format!("corrupt task_id: {e}")))?;
            if !check_run_grants_active_in_tx(tx, &profile_str, &task_id, &run_id_str)? {
                return Err(RunError::GrantRevoked(format!(
                    "read authority revoked for artifact {run_id}/{ref_id}"
                )));
            }
            Ok(StoredBlobRecord {
                run_id,
                ref_id,
                sha256,
                media_type,
                storage_rel_path,
            })
        })
    }

    /// Resolves a pinned evidence snapshot by `(run_id, ref_id)` after rechecking
    /// profile history access and current project + source read authorization.
    pub fn get_authorized_evidence(
        &self,
        caller: CallerContext,
        run_id: Uuid,
        ref_id: Uuid,
    ) -> Result<StoredBlobRecord, RunError> {
        check_caller_history_access(&caller, self.inner.profile_id)?;
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(RunError::ServiceDraining);
        }
        let mut guard = self
            .inner
            .conn
            .lock()
            .map_err(|_| RunError::Internal("state store mutex poisoned".into()))?;
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(RunError::ServiceDraining);
        }
        let conn = guard.as_mut().ok_or(RunError::ServiceDraining)?;
        let profile_str = self.inner.profile_id.to_string();
        let run_id_str = run_id.to_string();
        let ref_id_str = ref_id.to_string();

        run_read_tx(conn, &self.inner.closed, |tx| {
            #[allow(clippy::type_complexity)]
            let row: Option<(String, Option<String>, String, String, String)> = tx
                .query_row(
                    "SELECT project_id, source_id, sha256, media_type, storage_rel_path
                     FROM run_evidence
                     WHERE run_id = ?1 AND ref_id = ?2 AND profile_id = ?3",
                    params![&run_id_str, &ref_id_str, &profile_str],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )
                .optional()
                .map_err(|e| RunError::Internal(format!("query run_evidence: {e}")))?;
            let Some((project_id, source_id, sha256, media_type, storage_rel_path)) = row else {
                return Err(RunError::NotFound(format!(
                    "evidence not found: {run_id}/{ref_id}"
                )));
            };
            if query_project_grant(tx, &profile_str, &project_id)? != GrantStatus::Active {
                return Err(RunError::GrantRevoked(format!(
                    "project grant revoked: {project_id}"
                )));
            }
            if let Some(sid) = source_id.as_deref() {
                if query_source_grant(tx, &profile_str, &project_id, sid)? != GrantStatus::Active {
                    return Err(RunError::GrantRevoked(format!(
                        "source grant revoked: {project_id}/{sid}"
                    )));
                }
            }
            Ok(StoredBlobRecord {
                run_id,
                ref_id,
                sha256,
                media_type,
                storage_rel_path,
            })
        })
    }
}

fn map_evidence_row(
    r: &rusqlite::Row<'_>,
) -> rusqlite::Result<Result<PinnedEvidenceRecord, RunError>> {
    let run_id_str: String = r.get(0)?;
    let ref_id_str: String = r.get(1)?;
    let profile_id_str: String = r.get(2)?;
    let project_id: String = r.get(3)?;
    let source_id: Option<String> = r.get(4)?;
    let source_order: Option<i64> = r.get(5)?;
    let kind: String = r.get(6)?;
    let sha256: String = r.get(7)?;
    let media_type: String = r.get(8)?;
    let byte_len: i64 = r.get(9)?;
    let storage_rel_path: String = r.get(10)?;
    let vol: Option<i64> = r.get(11)?;
    let idx_hi: Option<i64> = r.get(12)?;
    let idx_lo: Option<i64> = r.get(13)?;
    let created_at: String = r.get(14)?;

    let parse = || -> Result<PinnedEvidenceRecord, RunError> {
        let run_id = Uuid::parse_str(&run_id_str)
            .map_err(|e| RunError::Internal(format!("corrupt evidence run_id: {e}")))?;
        let ref_id = Uuid::parse_str(&ref_id_str)
            .map_err(|e| RunError::Internal(format!("corrupt evidence ref_id: {e}")))?;
        let profile_id = Uuid::parse_str(&profile_id_str)
            .map_err(|e| RunError::Internal(format!("corrupt evidence profile_id: {e}")))?;
        let file_identity = match (vol, idx_hi, idx_lo) {
            (Some(v), Some(h), Some(l)) => Some(WindowsFileIdentity {
                volume_serial: v as u32,
                file_index_high: h as u32,
                file_index_low: l as u32,
            }),
            _ => None,
        };
        Ok(PinnedEvidenceRecord {
            run_id,
            ref_id,
            profile_id,
            project_id,
            source_id,
            source_order,
            kind,
            sha256,
            media_type,
            byte_len,
            storage_rel_path,
            file_identity,
            created_at,
        })
    };
    Ok(parse())
}

fn read_journal_in_tx(
    tx: &rusqlite::Transaction<'_>,
    run_id_str: &str,
) -> Result<JournalRecord, RunError> {
    #[allow(clippy::type_complexity)]
    let row: Option<(
        String,
        Option<String>,
        Option<String>,
        String,
        String,
        Option<String>,
    )> = tx
        .query_row(
            "SELECT phase, target_id, expected_sha256, checks_json, evidence_json, report_json
             FROM run_journal
             WHERE run_id = ?1",
            params![run_id_str],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            },
        )
        .optional()
        .map_err(|e| RunError::Internal(format!("query run_journal: {e}")))?;

    let Some((phase_str, target_id, expected_sha256, checks_json, evidence_json, report_json)) =
        row
    else {
        return Ok(JournalRecord::default());
    };

    let phase = JournalPhase::parse(&phase_str)
        .ok_or_else(|| RunError::Internal(format!("corrupt journal phase: {phase_str}")))?;
    let checks: Vec<Check> = serde_json::from_str(&checks_json)
        .map_err(|e| RunError::Internal(format!("corrupt journal checks_json: {e}")))?;
    let evidence: Vec<EvidenceRef> = serde_json::from_str(&evidence_json)
        .map_err(|e| RunError::Internal(format!("corrupt journal evidence_json: {e}")))?;
    let report = report_json
        .map(|s| serde_json::from_str::<ArtifactRef>(&s))
        .transpose()
        .map_err(|e| RunError::Internal(format!("corrupt journal report_json: {e}")))?;

    Ok(JournalRecord {
        phase: Some(phase),
        target_id,
        expected_sha256,
        checks,
        evidence,
        report,
    })
}

fn check_run_grants_active_in_tx(
    tx: &rusqlite::Transaction<'_>,
    profile_id: &str,
    task_id: &Uuid,
    run_id_str: &str,
) -> Result<bool, RunError> {
    if !check_task_grants_active_in_tx(tx, profile_id, task_id)? {
        return Ok(false);
    }
    let project_id: String = tx
        .query_row(
            "SELECT project_id FROM tasks WHERE task_id = ?1 AND profile_id = ?2",
            params![task_id.to_string(), profile_id],
            |r| r.get(0),
        )
        .map_err(|e| RunError::Internal(format!("query task project for run grants: {e}")))?;

    let selected: Option<String> = tx
        .query_row(
            "SELECT selected_option_id FROM run_decisions
             WHERE run_id = ?1 AND profile_id = ?2 AND status = 'selected'
             ORDER BY created_at DESC LIMIT 1",
            params![run_id_str, profile_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| RunError::Internal(format!("query selected option for run grants: {e}")))?
        .flatten();
    if let Some(opt) = selected {
        if query_source_grant(tx, profile_id, &project_id, &opt)? != GrantStatus::Active {
            return Ok(false);
        }
    }
    Ok(true)
}

fn read_run_evidence_refs_in_tx(
    tx: &rusqlite::Transaction<'_>,
    profile_id: &str,
    run_id_str: &str,
) -> Result<Vec<EvidenceRef>, RunError> {
    let mut stmt = tx
        .prepare(
            "SELECT ref_id, sha256, kind FROM run_evidence
             WHERE run_id = ?1 AND profile_id = ?2
             ORDER BY COALESCE(source_order, 9999) ASC, created_at ASC, ref_id ASC",
        )
        .map_err(|e| RunError::Internal(format!("prepare evidence refs query: {e}")))?;
    let rows = stmt
        .query_map(params![run_id_str, profile_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })
        .map_err(|e| RunError::Internal(format!("query evidence refs: {e}")))?;
    let mut out = Vec::new();
    for item in rows {
        let (ref_id_str, sha256, kind) =
            item.map_err(|e| RunError::Internal(format!("read evidence ref row: {e}")))?;
        let ref_id = Uuid::parse_str(&ref_id_str)
            .map_err(|e| RunError::Internal(format!("corrupt evidence ref_id: {e}")))?;
        out.push(EvidenceRef {
            ref_id,
            sha256: Some(sha256),
            kind: Some(kind),
        });
    }
    Ok(out)
}

fn check_task_grants_active_in_tx(
    tx: &rusqlite::Transaction<'_>,
    profile_id: &str,
    task_id: &Uuid,
) -> Result<bool, RunError> {
    let (project_id, source_ids_json): (String, String) = tx
        .query_row(
            "SELECT project_id, source_ids_json FROM tasks
             WHERE task_id = ?1 AND profile_id = ?2",
            params![task_id.to_string(), profile_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(|e| RunError::Internal(format!("query task grants: {e}")))?;
    let source_ids: Vec<String> = serde_json::from_str(&source_ids_json)
        .map_err(|e| RunError::Internal(format!("decode task source_ids: {e}")))?;

    if query_project_grant(tx, profile_id, &project_id)? != GrantStatus::Active {
        return Ok(false);
    }
    for source_id in &source_ids {
        if query_source_grant(tx, profile_id, &project_id, source_id)? != GrantStatus::Active {
            return Ok(false);
        }
    }
    Ok(true)
}

fn read_snapshot_in_tx(
    tx: &rusqlite::Transaction<'_>,
    profile_id: &str,
    run_id_str: &str,
) -> Result<Snapshot, RunError> {
    #[allow(clippy::type_complexity)]
    let row: Option<(
        String,
        String,
        i64,
        Option<String>,
        String,
        i64,
        i64,
        i64,
        Option<String>,
        Option<String>,
    )> = tx
        .query_row(
            "SELECT task_id, run_id, attempt_number, parent_run_id, state,
                    cancel_requested, cursor_seq, min_retained_seq,
                    decision_json, outcome_json
             FROM runs
             WHERE run_id = ?1 AND profile_id = ?2",
            params![run_id_str, profile_id],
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
                ))
            },
        )
        .optional()
        .map_err(|e| RunError::Internal(format!("query run snapshot: {e}")))?;

    let Some((
        task_id_str,
        run_id_val,
        attempt_number,
        parent_run_id_str,
        state_str,
        cancel_requested_int,
        cursor_seq,
        min_retained_seq,
        decision_json,
        outcome_json,
    )) = row
    else {
        return Err(RunError::NotFound(format!("run not found: {run_id_str}")));
    };

    let task_id = Uuid::parse_str(&task_id_str)
        .map_err(|e| RunError::Internal(format!("corrupt task_id: {e}")))?;
    let run_id = Uuid::parse_str(&run_id_val)
        .map_err(|e| RunError::Internal(format!("corrupt run_id: {e}")))?;
    let parent_run_id = parent_run_id_str
        .map(|s| Uuid::parse_str(&s))
        .transpose()
        .map_err(|e| RunError::Internal(format!("corrupt parent_run_id: {e}")))?;
    let state = RunState::parse(&state_str)
        .ok_or_else(|| RunError::Internal(format!("corrupt run state: {state_str}")))?;
    let decision = decision_json
        .map(|s| serde_json::from_str::<DecisionPrompt>(&s))
        .transpose()
        .map_err(|e| RunError::Internal(format!("corrupt decision_json: {e}")))?;
    let outcome = outcome_json
        .map(|s| serde_json::from_str::<Outcome>(&s))
        .transpose()
        .map_err(|e| RunError::Internal(format!("corrupt outcome_json: {e}")))?;

    Ok(Snapshot {
        task_id,
        run_id,
        attempt_number,
        parent_run_id,
        state,
        cancel_requested: cancel_requested_int != 0,
        cursor_seq,
        min_retained_seq,
        decision,
        outcome,
        extra: Default::default(),
    })
}

fn run_read_tx<T>(
    conn: &mut Connection,
    closed: &AtomicBool,
    mut f: impl FnMut(&rusqlite::Transaction<'_>) -> Result<T, RunError>,
) -> Result<T, RunError> {
    if closed.load(Ordering::SeqCst) {
        return Err(RunError::ServiceDraining);
    }
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Deferred)
        .map_err(|e| {
            if closed.load(Ordering::SeqCst) {
                RunError::ServiceDraining
            } else {
                RunError::Internal(format!("begin read tx: {e}"))
            }
        })?;
    if closed.load(Ordering::SeqCst) {
        return Err(RunError::ServiceDraining);
    }
    f(&tx)
}

fn run_immediate_run_tx<T>(
    conn: &mut Connection,
    closed: &AtomicBool,
    mut f: impl FnMut(&rusqlite::Transaction<'_>) -> Result<T, RunError>,
) -> Result<T, RunError> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        if closed.load(Ordering::SeqCst) {
            return Err(RunError::ServiceDraining);
        }
        match conn.transaction_with_behavior(TransactionBehavior::Immediate) {
            Ok(tx) => {
                if closed.load(Ordering::SeqCst) {
                    return Err(RunError::ServiceDraining);
                }
                let result = f(&tx)?;
                exec::sweep_terminal_usage(&tx)?;
                exec::workflow::sweep_terminal_steps(&tx)?;
                tx.commit().map_err(|e| {
                    if closed.load(Ordering::SeqCst) {
                        RunError::ServiceDraining
                    } else {
                        RunError::Internal(format!("commit run tx: {e}"))
                    }
                })?;
                return Ok(result);
            }
            Err(err) => {
                if closed.load(Ordering::SeqCst) {
                    return Err(RunError::ServiceDraining);
                }
                let is_busy = matches!(
                    err.sqlite_error_code(),
                    Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
                );
                if is_busy && std::time::Instant::now() < deadline {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                    continue;
                }
                return Err(RunError::Internal(format!("begin run tx: {err}")));
            }
        }
    }
}

fn run_immediate_tx<T>(
    conn: &mut Connection,
    closed: &AtomicBool,
    mut f: impl FnMut(&rusqlite::Transaction<'_>) -> Result<T, AdmissionError>,
) -> Result<T, AdmissionError> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        if closed.load(Ordering::SeqCst) {
            return Err(AdmissionError::ServiceDraining);
        }
        match conn.transaction_with_behavior(TransactionBehavior::Immediate) {
            Ok(tx) => {
                if closed.load(Ordering::SeqCst) {
                    return Err(AdmissionError::ServiceDraining);
                }
                let result = f(&tx)?;
                tx.commit().map_err(|e| {
                    if closed.load(Ordering::SeqCst) {
                        AdmissionError::ServiceDraining
                    } else {
                        AdmissionError::Internal(format!("commit admission tx: {e}"))
                    }
                })?;
                return Ok(result);
            }
            Err(err) => {
                if closed.load(Ordering::SeqCst) {
                    return Err(AdmissionError::ServiceDraining);
                }
                let is_busy = matches!(
                    err.sqlite_error_code(),
                    Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
                );
                if is_busy && std::time::Instant::now() < deadline {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                    continue;
                }
                return Err(AdmissionError::Internal(format!(
                    "begin admission tx: {err}"
                )));
            }
        }
    }
}

fn map_source_resolution_to_provisioning(err: SourceResolutionError) -> ProvisioningError {
    match err {
        SourceResolutionError::ScopeEscape(m) => ProvisioningError::ScopeEscape(m),
        SourceResolutionError::NotFound(m) => ProvisioningError::NotFound(m),
        SourceResolutionError::InvalidInput(m) => ProvisioningError::InvalidRequest(m),
        SourceResolutionError::GrantRevoked(m) | SourceResolutionError::CrossProjectDenied(m) => {
            ProvisioningError::GrantRevoked(m)
        }
        SourceResolutionError::ServiceDraining => ProvisioningError::ServiceDraining,
        other => ProvisioningError::Internal(other.to_string()),
    }
}

fn lookup_project_registration_receipt(
    conn: &Connection,
    profile_id: &str,
    command: &str,
    key: &IdempotencyKey,
    incoming: &SemanticRegisterProjectPayload,
) -> Result<Option<ProjectRegistration>, ProvisioningError> {
    let existing: Option<(i64, String, String)> = conn
        .query_row(
            "SELECT payload_version, semantic_payload_json, response_json
             FROM provisioning_receipts
             WHERE profile_id = ?1 AND command = ?2 AND idempotency_key = ?3",
            params![profile_id, command, key.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .map_err(|e| ProvisioningError::Internal(format!("query provisioning receipt: {e}")))?;

    let Some((stored_version, stored_json, response_json)) = existing else {
        return Ok(None);
    };
    let stored_payload: SemanticRegisterProjectPayload = serde_json::from_str(&stored_json)
        .map_err(|e| {
            ProvisioningError::Internal(format!("corrupt provisioning receipt payload: {e}"))
        })?;
    if stored_payload.version != stored_version {
        return Err(ProvisioningError::Internal(
            "provisioning receipt payload version mismatch".into(),
        ));
    }
    if &stored_payload != incoming {
        return Err(ProvisioningError::IdempotencyConflict);
    }
    let mut reg: ProjectRegistration = serde_json::from_str(&response_json).map_err(|e| {
        ProvisioningError::Internal(format!("corrupt provisioning receipt response: {e}"))
    })?;
    reg.replayed = true;
    Ok(Some(reg))
}

fn lookup_source_registration_receipt(
    conn: &Connection,
    profile_id: &str,
    command: &str,
    key: &IdempotencyKey,
    incoming: &SemanticRegisterSourcePayload,
) -> Result<Option<SourceRegistration>, ProvisioningError> {
    let existing: Option<(i64, String, String)> = conn
        .query_row(
            "SELECT payload_version, semantic_payload_json, response_json
             FROM provisioning_receipts
             WHERE profile_id = ?1 AND command = ?2 AND idempotency_key = ?3",
            params![profile_id, command, key.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .map_err(|e| ProvisioningError::Internal(format!("query provisioning receipt: {e}")))?;

    let Some((stored_version, stored_json, response_json)) = existing else {
        return Ok(None);
    };
    let stored_payload: SemanticRegisterSourcePayload = serde_json::from_str(&stored_json)
        .map_err(|e| {
            ProvisioningError::Internal(format!("corrupt provisioning receipt payload: {e}"))
        })?;
    if stored_payload.version != stored_version {
        return Err(ProvisioningError::Internal(
            "provisioning receipt payload version mismatch".into(),
        ));
    }
    if &stored_payload != incoming {
        return Err(ProvisioningError::IdempotencyConflict);
    }
    let mut reg: SourceRegistration = serde_json::from_str(&response_json).map_err(|e| {
        ProvisioningError::Internal(format!("corrupt provisioning receipt response: {e}"))
    })?;
    reg.replayed = true;
    Ok(Some(reg))
}

fn run_immediate_tx_provisioning<T>(
    conn: &mut Connection,
    closed: &AtomicBool,
    mut f: impl FnMut(&rusqlite::Transaction<'_>) -> Result<T, ProvisioningError>,
) -> Result<T, ProvisioningError> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        if closed.load(Ordering::SeqCst) {
            return Err(ProvisioningError::ServiceDraining);
        }
        match conn.transaction_with_behavior(TransactionBehavior::Immediate) {
            Ok(tx) => {
                if closed.load(Ordering::SeqCst) {
                    return Err(ProvisioningError::ServiceDraining);
                }
                let result = f(&tx)?;
                tx.commit().map_err(|e| {
                    if closed.load(Ordering::SeqCst) {
                        ProvisioningError::ServiceDraining
                    } else {
                        ProvisioningError::Internal(format!("commit provisioning tx: {e}"))
                    }
                })?;
                return Ok(result);
            }
            Err(err) => {
                if closed.load(Ordering::SeqCst) {
                    return Err(ProvisioningError::ServiceDraining);
                }
                let is_busy = matches!(
                    err.sqlite_error_code(),
                    Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
                );
                if is_busy && std::time::Instant::now() < deadline {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                    continue;
                }
                return Err(ProvisioningError::Internal(format!(
                    "begin provisioning tx: {err}"
                )));
            }
        }
    }
}

fn query_project_grant(
    tx: &rusqlite::Transaction<'_>,
    profile_id: &str,
    project_id: &str,
) -> Result<GrantStatus, AdmissionError> {
    let active: Option<i64> = tx
        .query_row(
            "SELECT grant_active FROM fixture_projects WHERE profile_id = ?1 AND project_id = ?2",
            params![profile_id, project_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| AdmissionError::Internal(format!("query project grant: {e}")))?;
    Ok(match active {
        None => GrantStatus::NotFound,
        Some(0) => GrantStatus::Revoked,
        Some(_) => GrantStatus::Active,
    })
}

fn query_source_grant(
    tx: &rusqlite::Transaction<'_>,
    profile_id: &str,
    project_id: &str,
    source_id: &str,
) -> Result<GrantStatus, AdmissionError> {
    let active: Option<i64> = tx
        .query_row(
            "SELECT grant_active FROM fixture_sources
             WHERE profile_id = ?1 AND project_id = ?2 AND source_id = ?3",
            params![profile_id, project_id, source_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| AdmissionError::Internal(format!("query source grant: {e}")))?;
    Ok(match active {
        None => GrantStatus::NotFound,
        Some(0) => GrantStatus::Revoked,
        Some(_) => GrantStatus::Active,
    })
}

pub fn migrate(db: &mut Connection, profile_id: Uuid) -> Result<()> {
    migrate_through(db, profile_id, DB_SCHEMA_VERSION)
}

/// Applies the real migrations up to and including `target` (at most the current schema).
/// Tests use it to build a genuine older profile; the runner always migrates to the current one.
#[doc(hidden)]
pub fn migrate_through(db: &mut Connection, profile_id: Uuid, target: i64) -> Result<()> {
    let target = target.min(DB_SCHEMA_VERSION);
    db.execute_batch(
        "PRAGMA foreign_keys = ON;
         PRAGMA journal_mode = WAL;
         PRAGMA synchronous = FULL;
         PRAGMA busy_timeout = 5000;",
    )
    .context("configure sqlite pragmas")?;

    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);",
    )
    .context("ensure meta table")?;

    let stored_profile: Option<String> = db
        .query_row(
            "SELECT value FROM meta WHERE key = 'profile_id'",
            [],
            |row| row.get(0),
        )
        .optional()
        .context("read meta.profile_id")?;

    match stored_profile {
        Some(value) => {
            if value != profile_id.to_string() {
                bail!("profile_identity_missing");
            }
        }
        None => {
            db.execute(
                "INSERT INTO meta (key, value) VALUES ('profile_id', ?1)",
                [profile_id.to_string()],
            )
            .context("insert meta.profile_id")?;
        }
    }

    let current_version: i64 = match db
        .query_row(
            "SELECT value FROM meta WHERE key = 'db_schema_version'",
            [],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .context("read meta.db_schema_version")?
    {
        Some(raw) => raw.parse::<i64>().context("parse meta.db_schema_version")?,
        None => 0,
    };

    if current_version > DB_SCHEMA_VERSION {
        bail!(
            "unsupported_schema_version: database is v{current_version}, service supports up to v{DB_SCHEMA_VERSION}"
        );
    }

    if current_version < 1 && target >= 1 {
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO meta (key, value) VALUES ('db_schema_version', '1')
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            [],
        )?;
        tx.commit()?;
    }

    if current_version < 2 && target >= 2 {
        apply_v2_migration(db)?;
    }

    if current_version < 3 && target >= 3 {
        apply_v3_migration(db)?;
    }

    if current_version < 4 && target >= 4 {
        apply_v4_migration(db)?;
    }

    if current_version < 5 && target >= 5 {
        apply_v5_migration(db)?;
    }

    if current_version < 6 && target >= 6 {
        apply_v6_migration(db)?;
    }

    if current_version < 7 && target >= 7 {
        apply_v7_migration(db)?;
    }

    if current_version < 8 && target >= 8 {
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute_batch(crate::workspace::db::V8_SQL)
            .context("apply v8 sqlite migration")?;
        tx.commit().context("commit v8 sqlite migration")?;
    }

    if current_version < 9 && target >= 9 {
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute_batch(exec::workflow::V9_SQL)
            .context("apply v9 sqlite migration")?;
        tx.commit().context("commit v9 sqlite migration")?;
    }

    Ok(())
}

fn apply_v2_migration(db: &mut Connection) -> Result<()> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS fixture_projects (
             profile_id TEXT NOT NULL,
             project_id TEXT NOT NULL,
             grant_active INTEGER NOT NULL CHECK (grant_active IN (0, 1)),
             created_at TEXT NOT NULL,
             updated_at TEXT NOT NULL,
             PRIMARY KEY (profile_id, project_id)
         );

         CREATE TABLE IF NOT EXISTS fixture_sources (
             profile_id TEXT NOT NULL,
             project_id TEXT NOT NULL,
             source_id TEXT NOT NULL,
             source_path TEXT,
             grant_active INTEGER NOT NULL CHECK (grant_active IN (0, 1)),
             created_at TEXT NOT NULL,
             updated_at TEXT NOT NULL,
             PRIMARY KEY (profile_id, project_id, source_id),
             FOREIGN KEY (profile_id, project_id) REFERENCES fixture_projects(profile_id, project_id)
         );

         CREATE TABLE IF NOT EXISTS tasks (
             task_id TEXT PRIMARY KEY,
             profile_id TEXT NOT NULL,
             project_id TEXT NOT NULL,
             goal TEXT NOT NULL,
             source_ids_json TEXT NOT NULL,
             created_at TEXT NOT NULL
         );

         CREATE TABLE IF NOT EXISTS runs (
             run_id TEXT PRIMARY KEY,
             task_id TEXT NOT NULL,
             profile_id TEXT NOT NULL,
             attempt_number INTEGER NOT NULL CHECK (attempt_number >= 1),
             parent_run_id TEXT,
             state TEXT NOT NULL CHECK (state IN (
                 'queued', 'running', 'waiting_for_input', 'verifying',
                 'succeeded', 'failed', 'cancelled', 'interrupted'
             )),
             cancel_requested INTEGER NOT NULL DEFAULT 0 CHECK (cancel_requested IN (0, 1)),
             cursor_seq INTEGER NOT NULL CHECK (cursor_seq >= 1),
             min_retained_seq INTEGER NOT NULL CHECK (min_retained_seq >= 1),
             created_at TEXT NOT NULL,
             updated_at TEXT NOT NULL,
             FOREIGN KEY (task_id) REFERENCES tasks(task_id),
             FOREIGN KEY (parent_run_id) REFERENCES runs(run_id),
             UNIQUE (task_id, attempt_number)
         );

         CREATE UNIQUE INDEX IF NOT EXISTS idx_runs_one_nonterminal_per_task
             ON runs(task_id)
             WHERE state IN ('queued', 'running', 'waiting_for_input', 'verifying');

         CREATE TABLE IF NOT EXISTS run_events (
             run_id TEXT NOT NULL,
             seq INTEGER NOT NULL CHECK (seq >= 1),
             event_type TEXT NOT NULL CHECK (event_type IN (
                 'admitted', 'state_changed', 'cancel_requested',
                 'decision_requested', 'decision_resolved', 'settled'
             )),
             state TEXT NOT NULL CHECK (state IN (
                 'queued', 'running', 'waiting_for_input', 'verifying',
                 'succeeded', 'failed', 'cancelled', 'interrupted'
             )),
             occurred_at TEXT NOT NULL,
             payload_json TEXT NOT NULL DEFAULT '{}',
             PRIMARY KEY (run_id, seq),
             FOREIGN KEY (run_id) REFERENCES runs(run_id)
         );

         CREATE TABLE IF NOT EXISTS idempotency_receipts (
             profile_id TEXT NOT NULL,
             command TEXT NOT NULL CHECK (command IN ('submit', 'retry')),
             idempotency_key TEXT NOT NULL,
             payload_version INTEGER NOT NULL,
             semantic_payload_json TEXT NOT NULL,
             task_id TEXT NOT NULL,
             run_id TEXT NOT NULL,
             created_at TEXT NOT NULL,
             PRIMARY KEY (profile_id, command, idempotency_key),
             FOREIGN KEY (task_id) REFERENCES tasks(task_id),
             FOREIGN KEY (run_id) REFERENCES runs(run_id)
         );

         INSERT INTO meta (key, value) VALUES ('db_schema_version', '2')
             ON CONFLICT(key) DO UPDATE SET value = excluded.value;",
    )
    .context("apply v2 sqlite migration")?;
    tx.commit().context("commit v2 sqlite migration")?;
    Ok(())
}

fn apply_v3_migration(db: &mut Connection) -> Result<()> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute_batch(
        "ALTER TABLE runs ADD COLUMN decision_json TEXT;
         ALTER TABLE runs ADD COLUMN outcome_json TEXT;
         INSERT INTO meta (key, value) VALUES ('db_schema_version', '3')
             ON CONFLICT(key) DO UPDATE SET value = excluded.value;",
    )
    .context("apply v3 sqlite migration")?;
    tx.commit().context("commit v3 sqlite migration")?;
    Ok(())
}

fn apply_v4_migration(db: &mut Connection) -> Result<()> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS run_journal (
             run_id TEXT PRIMARY KEY,
             phase TEXT NOT NULL CHECK (phase IN (
                 'none', 'intent_recorded', 'published_owned', 'ambiguous', 'receipt_committed'
             )),
             target_id TEXT,
             expected_sha256 TEXT,
             checks_json TEXT NOT NULL DEFAULT '[]',
             evidence_json TEXT NOT NULL DEFAULT '[]',
             report_json TEXT,
             updated_at TEXT NOT NULL,
             FOREIGN KEY (run_id) REFERENCES runs(run_id)
         );
         INSERT INTO meta (key, value) VALUES ('db_schema_version', '4')
             ON CONFLICT(key) DO UPDATE SET value = excluded.value;",
    )
    .context("apply v4 sqlite migration")?;
    tx.commit().context("commit v4 sqlite migration")?;
    Ok(())
}

fn apply_v5_migration(db: &mut Connection) -> Result<()> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute_batch(
        "ALTER TABLE fixture_projects ADD COLUMN scope_root TEXT;
         ALTER TABLE fixture_sources ADD COLUMN registration_rev INTEGER NOT NULL DEFAULT 1;

         ALTER TABLE run_journal ADD COLUMN target_rel_path TEXT;
         ALTER TABLE run_journal ADD COLUMN target_volume_serial INTEGER;
         ALTER TABLE run_journal ADD COLUMN target_file_index_high INTEGER;
         ALTER TABLE run_journal ADD COLUMN target_file_index_low INTEGER;
         ALTER TABLE run_journal ADD COLUMN selected_source_id TEXT;

         CREATE TABLE IF NOT EXISTS run_evidence (
             run_id TEXT NOT NULL,
             ref_id TEXT NOT NULL,
             profile_id TEXT NOT NULL,
             project_id TEXT NOT NULL,
             source_id TEXT,
             source_order INTEGER,
             kind TEXT NOT NULL CHECK (kind IN ('source_snapshot', 'check_input')),
             sha256 TEXT NOT NULL,
             media_type TEXT NOT NULL,
             byte_len INTEGER NOT NULL CHECK (byte_len >= 0),
             storage_rel_path TEXT NOT NULL,
             volume_serial INTEGER,
             file_index_high INTEGER,
             file_index_low INTEGER,
             created_at TEXT NOT NULL,
             PRIMARY KEY (run_id, ref_id),
             FOREIGN KEY (run_id) REFERENCES runs(run_id)
         );

         CREATE TABLE IF NOT EXISTS run_decisions (
             decision_id TEXT PRIMARY KEY,
             run_id TEXT NOT NULL,
             profile_id TEXT NOT NULL,
             kind TEXT NOT NULL CHECK (kind IN ('select_source')),
             option_ids_json TEXT NOT NULL,
             expires_at TEXT NOT NULL,
             status TEXT NOT NULL CHECK (status IN ('open', 'selected', 'denied', 'expired', 'closed')),
             selected_option_id TEXT,
             response_action TEXT CHECK (response_action IN ('select', 'deny')),
             resolved_at TEXT,
             created_at TEXT NOT NULL,
             FOREIGN KEY (run_id) REFERENCES runs(run_id)
         );

         CREATE TABLE IF NOT EXISTS run_artifacts (
             run_id TEXT NOT NULL,
             ref_id TEXT NOT NULL,
             profile_id TEXT NOT NULL,
             project_id TEXT NOT NULL,
             kind TEXT NOT NULL CHECK (kind IN ('report')),
             sha256 TEXT NOT NULL,
             media_type TEXT NOT NULL,
             byte_len INTEGER NOT NULL CHECK (byte_len >= 0),
             storage_rel_path TEXT NOT NULL,
             volume_serial INTEGER,
             file_index_high INTEGER,
             file_index_low INTEGER,
             created_at TEXT NOT NULL,
             PRIMARY KEY (run_id, ref_id),
             FOREIGN KEY (run_id) REFERENCES runs(run_id)
         );

         INSERT INTO meta (key, value) VALUES ('db_schema_version', '5')
             ON CONFLICT(key) DO UPDATE SET value = excluded.value;",
    )
    .context("apply v5 sqlite migration")?;
    tx.commit().context("commit v5 sqlite migration")?;
    Ok(())
}

fn apply_v7_migration(db: &mut Connection) -> Result<()> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute_batch(exec::V7_SQL)
        .context("apply v7 sqlite migration")?;
    tx.commit().context("commit v7 sqlite migration")?;
    Ok(())
}

fn apply_v6_migration(db: &mut Connection) -> Result<()> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS provisioning_receipts (
             profile_id TEXT NOT NULL,
             command TEXT NOT NULL CHECK (command IN ('register_project', 'register_source')),
             idempotency_key TEXT NOT NULL,
             payload_version INTEGER NOT NULL,
             semantic_payload_json TEXT NOT NULL,
             project_id TEXT NOT NULL,
             source_id TEXT,
             response_json TEXT NOT NULL,
             created_at TEXT NOT NULL,
             PRIMARY KEY (profile_id, command, idempotency_key)
         );
         INSERT INTO meta (key, value) VALUES ('db_schema_version', '6')
             ON CONFLICT(key) DO UPDATE SET value = excluded.value;",
    )
    .context("apply v6 sqlite migration")?;
    tx.commit().context("commit v6 sqlite migration")?;
    Ok(())
}
