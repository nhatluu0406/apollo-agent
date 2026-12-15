use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::{bail, Context, Result};
use apollo_core::admission::{
    authorize_new_submission, check_caller_history_access, check_replay_equivalence,
    initial_admitted_event, AdmissionError, CallerContext, GrantStatus, IdempotencyKey,
    LogicalCommand, SemanticSubmitPayload,
};
use apollo_core::wire::Admission;
use apollo_core::DB_SCHEMA_VERSION;
use chrono::{SecondsFormat, Utc};
use rusqlite::{params, Connection, InterruptHandle, OptionalExtension, TransactionBehavior};
use uuid::Uuid;

struct StoreInner {
    profile_id: Uuid,
    closed: Arc<AtomicBool>,
    conn: Mutex<Option<Connection>>,
    interrupt_handle: InterruptHandle,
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
            }),
        }
    }

    pub fn profile_id(&self) -> Uuid {
        self.inner.profile_id
    }

    pub fn is_closed(&self) -> bool {
        self.inner.closed.load(Ordering::SeqCst)
    }

    /// Marks the store closed, interrupts any in-flight SQLite busy-wait,
    /// waits for any active DB operation holding the mutex to finish, and
    /// drops the underlying SQLite `Connection` before returning.
    ///
    /// After `close()` returns, no queued or in-flight DB operation can start
    /// or commit, and all SQLite file handles are closed.
    pub fn close(&self) {
        self.inner.closed.store(true, Ordering::SeqCst);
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

        run_immediate_tx(conn, &self.inner.closed, |tx| {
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
        })
    }

    /// Synthetic profile fixture helper: registers (or re-activates) a project grant.
    /// Not exposed over HTTP.
    pub fn register_fixture_project(&self, project_id: &str) -> Result<()> {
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
            "INSERT INTO fixture_projects (profile_id, project_id, grant_active, created_at, updated_at)
             VALUES (?1, ?2, 1, ?3, ?3)
             ON CONFLICT(profile_id, project_id) DO UPDATE SET grant_active = 1, updated_at = excluded.updated_at",
            params![self.inner.profile_id.to_string(), project_id, &now],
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
            "INSERT INTO fixture_sources (profile_id, project_id, source_id, source_path, grant_active, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, 1, ?5, ?5)
             ON CONFLICT(profile_id, project_id, source_id) DO UPDATE SET
                 source_path = excluded.source_path,
                 grant_active = 1,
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
            "UPDATE fixture_sources SET grant_active = 0, updated_at = ?4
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
