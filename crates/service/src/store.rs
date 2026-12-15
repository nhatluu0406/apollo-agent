use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::{bail, Context, Result};
use apollo_core::admission::{
    authorize_new_submission, check_caller_history_access, check_replay_equivalence,
    initial_admitted_event, AdmissionError, CallerContext, GrantStatus, IdempotencyKey,
    LogicalCommand, SemanticSubmitPayload,
};
use apollo_core::runs::{
    build_event, check_retry_replay_equivalence, classify_restart_run, evaluate_stop,
    validate_cursor, validate_retry_target, validate_state_transition, EventKind, JournalPhase,
    JournalRecord, RecoveryAction, RunError, SemanticRetryPayload, StopAction,
};
use apollo_core::sources::{SourceResolutionError, WindowsFileIdentity};
use apollo_core::wire::{
    Admission, ArtifactRef, Check, DecisionPrompt, Event, EvidenceRef, Outcome, RunState, Snapshot,
};
use apollo_core::DB_SCHEMA_VERSION;
use chrono::{DateTime, SecondsFormat, Utc};
use rusqlite::{params, Connection, InterruptHandle, OptionalExtension, TransactionBehavior};
use std::path::Path;
use tokio::sync::Notify;
use uuid::Uuid;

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
    closed: Arc<AtomicBool>,
    conn: Mutex<Option<Connection>>,
    interrupt_handle: InterruptHandle,
    event_notify: Arc<Notify>,
}

#[derive(Clone)]
pub struct StateStore {
    inner: Arc<StoreInner>,
}

impl StateStore {
    pub fn new(conn: Connection, profile_id: Uuid) -> Self {
        // Use a short SQLite busy_timeout so contended BEGIN IMMEDIATE checks
        // `closed` promptly during shutdown while our retry loop provides the
        // full bounded wait during normal operation.
        let _ = conn.busy_timeout(std::time::Duration::from_millis(25));
        let interrupt_handle = conn.get_interrupt_handle();
        Self {
            inner: Arc::new(StoreInner {
                profile_id,
                closed: Arc::new(AtomicBool::new(false)),
                conn: Mutex::new(Some(conn)),
                interrupt_handle,
                event_notify: Arc::new(Notify::new()),
            }),
        }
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
        let mut guard = self
            .inner
            .conn
            .lock()
            .map_err(|_| anyhow::anyhow!("state store mutex poisoned"))?;
        let conn = guard
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("state store closed"))?;
        let profile_str = self.inner.profile_id.to_string();
        let now_dt = Utc::now();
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
            for run_id_str in run_ids {
                let snap = read_snapshot_in_tx(tx, &profile_str, &run_id_str)?;
                let journal = read_journal_in_tx(tx, &run_id_str)?;
                let grants_active = check_task_grants_active_in_tx(tx, &profile_str, &snap.task_id)?;
                let decision_expired = snap
                    .decision
                    .as_ref()
                    .and_then(|d| DateTime::parse_from_rfc3339(&d.expires_at).ok())
                    .is_some_and(|exp| exp.with_timezone(&Utc) <= now_dt);

                if let RecoveryAction::Settle {
                    state,
                    outcome,
                    mark_receipt_committed,
                } = classify_restart_run(&snap, decision_expired, grants_active, &journal)
                {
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

                    if mark_receipt_committed {
                        tx.execute(
                            "UPDATE run_journal SET phase = 'receipt_committed', updated_at = ?1
                             WHERE run_id = ?2",
                            params![&now_str, &run_id_str],
                        )
                        .map_err(|e| RunError::Internal(format!("update recovered journal: {e}")))?;
                    }
                    count += 1;
                }
            }
            Ok(count)
        })
        .map_err(|e| anyhow::anyhow!("startup recovery failed: {e}"))?;

        Ok(settled)
    }

    /// Idempotent Stop by exact `run_id`. Remains available to the authenticated profile
    /// even after source or project grants have been revoked.
    pub fn stop_run(&self, caller: CallerContext, run_id: Uuid) -> Result<Snapshot, RunError> {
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

        let (snapshot, changed) = run_immediate_run_tx(conn, &self.inner.closed, |tx| {
            let current = read_snapshot_in_tx(tx, &profile_str, &run_id_str)?;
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
                    .map_err(|e| RunError::Internal(format!("mark cancel_requested: {e}")))?;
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
                StopAction::SettleCancelled(outcome) => {
                    let next_seq = current.cursor_seq + 1;
                    let now = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
                    let outcome_json = serde_json::to_string(&outcome)
                        .map_err(|e| RunError::Internal(format!("encode stop outcome: {e}")))?;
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
                    .map_err(|e| RunError::Internal(format!("settle cancelled run: {e}")))?;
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
        })?;

        if changed {
            self.inner.event_notify.notify_waiters();
        }
        Ok(snapshot)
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
                if snap
                    .outcome
                    .as_ref()
                    .is_some_and(|o| o.reconciliation_required)
                    || journal.effective_phase().is_ambiguous_on_restart()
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
            let (project_id, source_ids_json): (String, String) = tx
                .query_row(
                    "SELECT project_id, source_ids_json FROM tasks
                     WHERE task_id = ?1 AND profile_id = ?2",
                    params![&task_id_str, &profile_str],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .map_err(|e| RunError::Internal(format!("query task for retry: {e}")))?;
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

    if current_version < 1 {
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO meta (key, value) VALUES ('db_schema_version', '1')
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            [],
        )?;
        tx.commit()?;
    }

    if current_version < 2 {
        apply_v2_migration(db)?;
    }

    if current_version < 3 {
        apply_v3_migration(db)?;
    }

    if current_version < 4 {
        apply_v4_migration(db)?;
    }

    if current_version < 5 {
        apply_v5_migration(db)?;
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
