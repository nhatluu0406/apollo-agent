//! FD1.2a workspace service: binding, status, root validation, select and locate
//! (`contracts/v1/documents.md` sections 2 to 4), with document revisions in [`docs`] and the
//! relocate, backup and restore operations in [`ops`].
//!
//! All workspace mutations and document writes serialize through one lock. Filesystem work runs
//! outside the store mutex; each store change commits in one immediate transaction.

pub mod db;
pub mod docs;
pub mod fsops;
pub mod markdown;
pub mod ops;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use apollo_core::documents::{
    BindingEnd, CandidateSummary, CheckReason, Existing, LocateWorkspace, MarkerState,
    OperationKind, PreviousBinding, SelectMode, SelectWorkspace, UnavailableReason, Verdict,
    WorkspaceCandidate, WorkspaceKind, WorkspaceMarker, WorkspaceOperation, WorkspaceSelection,
    WorkspaceSetup, WorkspaceState, WorkspaceStatus, WorkspaceTarget,
};
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::store::StateStore;
use fsops::{now_rfc3339, RootContent};

pub const MAX_PREVIOUS: usize = 16;

/// Typed workspace and document failures (documents contract section 7).
#[derive(Debug, Clone, PartialEq)]
pub enum WsError {
    RootInvalid(CheckReason),
    Unselected(WorkspaceSetup),
    Unavailable {
        workspace_id: Uuid,
        reason: UnavailableReason,
    },
    Busy {
        operation_id: Uuid,
        kind: OperationKind,
    },
    AlreadySelected {
        workspace_id: Uuid,
        binding_rev: u64,
    },
    BindingConflict {
        expected: u64,
        current: u64,
    },
    Mismatch(&'static str),
    Foreign,
    OperationCommitted(Uuid),
    PlanStale {
        plan_id: Uuid,
        reviewed: u64,
        current: u64,
    },
    Incompatible(&'static str),
    RevisionConflict {
        document_id: Uuid,
        expected_parent: u64,
        current_revision: u64,
        current_sha256: String,
        external_edit_recorded: Option<u64>,
    },
    PathOccupied {
        collection_id: Uuid,
        path: String,
        document_id: Uuid,
    },
    RevisionMismatch {
        document_id: Uuid,
        revision: u64,
        expected: String,
        recorded: String,
    },
    RevisionUnavailable {
        document_id: Uuid,
        revision: u64,
    },
    InvalidRequest(String),
    NotFound(String),
    GrantRevoked(String),
    ScopeEscape(String),
    IdempotencyConflict,
    ServiceDraining,
    Internal(String),
}

impl WsError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::RootInvalid(_) => "workspace_root_invalid",
            Self::Unselected(_) => "workspace_unselected",
            Self::Unavailable { .. } => "workspace_unavailable",
            Self::Busy { .. } => "workspace_busy",
            Self::AlreadySelected { .. } => "workspace_already_selected",
            Self::BindingConflict { .. } => "binding_conflict",
            Self::Mismatch(_) => "workspace_mismatch",
            Self::Foreign => "workspace_foreign",
            Self::OperationCommitted(_) => "operation_committed",
            Self::PlanStale { .. } => "backup_plan_stale",
            Self::Incompatible(_) => "backup_incompatible",
            Self::RevisionConflict { .. } => "revision_conflict",
            Self::PathOccupied { .. } => "path_occupied",
            Self::RevisionMismatch { .. } => "revision_mismatch",
            Self::RevisionUnavailable { .. } => "revision_unavailable",
            Self::InvalidRequest(_) => "invalid_request",
            Self::NotFound(_) => "not_found",
            Self::GrantRevoked(_) => "grant_revoked",
            Self::ScopeEscape(_) => "scope_escape",
            Self::IdempotencyConflict => "idempotency_conflict",
            Self::ServiceDraining => "service_draining",
            Self::Internal(_) => "internal_error",
        }
    }

    pub fn http_status(&self) -> u16 {
        match self {
            Self::RootInvalid(_) | Self::InvalidRequest(_) => 400,
            Self::GrantRevoked(_) | Self::ScopeEscape(_) => 403,
            Self::NotFound(_) => 404,
            Self::RevisionUnavailable { .. } => 410,
            Self::ServiceDraining => 503,
            Self::Internal(_) => 500,
            _ => 409,
        }
    }

    pub fn message(&self) -> String {
        match self {
            Self::InvalidRequest(m)
            | Self::NotFound(m)
            | Self::GrantRevoked(m)
            | Self::ScopeEscape(m)
            | Self::Internal(m) => m.clone(),
            other => other.code().replace('_', " "),
        }
    }

    pub fn details(&self) -> Value {
        fn s<T: serde::Serialize>(v: T) -> Value {
            serde_json::to_value(v).unwrap_or(Value::Null)
        }
        match self {
            Self::RootInvalid(reason) => json!({ "reason": s(reason) }),
            Self::Unselected(setup) => json!({ "setup": s(setup) }),
            Self::Unavailable {
                workspace_id,
                reason,
            } => {
                json!({ "workspace_id": workspace_id, "reason": s(reason) })
            }
            Self::Busy { operation_id, kind } => {
                json!({ "operation_id": operation_id, "kind": s(kind) })
            }
            Self::AlreadySelected {
                workspace_id,
                binding_rev,
            } => {
                json!({ "workspace_id": workspace_id, "binding_rev": binding_rev })
            }
            Self::BindingConflict { expected, current } => {
                json!({ "expected_binding_rev": expected, "binding_rev": current })
            }
            Self::Mismatch(found) => json!({ "found": found }),
            Self::OperationCommitted(id) => json!({ "operation_id": id }),
            Self::PlanStale {
                plan_id,
                reviewed,
                current,
            } => json!({
                "plan_id": plan_id, "reviewed_bytes": reviewed, "current_bytes": current
            }),
            Self::Incompatible(reason) => json!({ "reason": reason }),
            Self::RevisionConflict {
                document_id,
                expected_parent,
                current_revision,
                current_sha256,
                external_edit_recorded,
            } => json!({
                "document_id": document_id,
                "expected_parent": expected_parent,
                "current_revision": current_revision,
                "current_sha256": current_sha256,
                "external_edit_recorded": external_edit_recorded,
            }),
            Self::PathOccupied {
                collection_id,
                path,
                document_id,
            } => json!({
                "collection_id": collection_id, "path": path, "document_id": document_id
            }),
            Self::RevisionMismatch {
                document_id,
                revision,
                expected,
                recorded,
            } => json!({
                "document_id": document_id,
                "revision": revision,
                "expected_sha256": expected,
                "recorded_sha256": recorded,
            }),
            Self::RevisionUnavailable {
                document_id,
                revision,
            } => {
                json!({ "document_id": document_id, "revision": revision })
            }
            _ => json!({}),
        }
    }
}

impl From<rusqlite::Error> for WsError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Internal(format!("store: {e}"))
    }
}

pub(crate) fn io_err(context: &str) -> impl Fn(std::io::Error) -> WsError + '_ {
    move |e| WsError::Internal(format!("{context}: {e}"))
}

/// Test-only synchronization points for operation phases. Not exposed over HTTP or CLI.
pub trait OperationHook: Send + Sync {
    /// Called after each copied item during `copying`.
    fn after_copy_item(&self, _operation_id: Uuid, _done: u64) {}
    /// Called before the switch transaction.
    fn before_switch(&self, _operation_id: Uuid) {}
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Bound {
    pub workspace_id: Uuid,
    pub copy_id: Uuid,
    pub kind: WorkspaceKind,
    pub root: String,
}

#[derive(Debug, Clone)]
pub(crate) struct Binding {
    pub rev: u64,
    pub bound: Option<Bound>,
}

/// The canonical, validated target of a workspace request.
#[derive(Debug, Clone)]
pub(crate) struct Validated {
    pub root: String,
    pub kind: WorkspaceKind,
    pub content: RootContent,
    pub free_bytes: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Purpose {
    /// Rules 1 to 7; content is reported, not required.
    Inspect,
    /// Rules 1 to 7 and rule 8.
    EmptyTarget,
}

pub struct Workspaces {
    pub(crate) store: StateStore,
    pub(crate) profile_id: Uuid,
    pub(crate) data_root: String,
    pub(crate) portable_root: String,
    pub(crate) lock: Mutex<()>,
    pub(crate) cancels: Mutex<HashMap<Uuid, Arc<AtomicBool>>>,
    pub(crate) hook: Option<Arc<dyn OperationHook>>,
}

impl Workspaces {
    pub fn new(store: StateStore, data_root: &Path, hook: Option<Arc<dyn OperationHook>>) -> Self {
        let profile_id = store.profile_id();
        let raw = fsops::normalize(data_root);
        let data_root = fsops::open_root(&raw)
            .ok()
            .filter(|o| o.exists)
            .map(|o| o.canonical)
            .unwrap_or(raw);
        let portable_root = format!("{}\\workspace", data_root.trim_end_matches('\\'));
        Self {
            store,
            profile_id,
            data_root,
            portable_root,
            lock: Mutex::new(()),
            cancels: Mutex::new(HashMap::new()),
            hook,
        }
    }

    pub fn portable_root(&self) -> &str {
        &self.portable_root
    }

    pub(crate) fn guard(&self) -> Result<std::sync::MutexGuard<'_, ()>, WsError> {
        if self.store.is_closed() {
            return Err(WsError::ServiceDraining);
        }
        self.lock
            .lock()
            .map_err(|_| WsError::Internal("workspace lock poisoned".into()))
    }

    /// Runs `f` on the profile store connection.
    pub(crate) fn db<T>(
        &self,
        f: impl FnOnce(&Connection) -> Result<T, WsError>,
    ) -> Result<T, WsError> {
        if self.store.is_closed() {
            return Err(WsError::ServiceDraining);
        }
        let mut out: Option<Result<T, WsError>> = None;
        self.store
            .with_connection(|conn| {
                out = Some(f(conn));
                Ok(())
            })
            .map_err(|_| WsError::ServiceDraining)?;
        out.unwrap_or(Err(WsError::ServiceDraining))
    }

    /// Runs `f` in one immediate transaction.
    pub(crate) fn tx<T>(
        &self,
        f: impl FnOnce(&Transaction<'_>) -> Result<T, WsError>,
    ) -> Result<T, WsError> {
        self.db(|conn| {
            let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
            let out = f(&tx)?;
            tx.commit()?;
            Ok(out)
        })
    }

    // ------------------------------------------------------------------ binding

    pub(crate) fn binding(conn: &Connection) -> Result<Binding, WsError> {
        let row = conn.query_row(
            "SELECT binding_rev, workspace_id, copy_id, kind, root FROM workspace_binding
             WHERE singleton = 1",
            [],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, Option<String>>(4)?,
                ))
            },
        )?;
        let bound = match (row.1, row.2, row.3, row.4) {
            (Some(ws), Some(copy), Some(kind), Some(root)) => Some(Bound {
                workspace_id: parse_uuid(&ws)?,
                copy_id: parse_uuid(&copy)?,
                kind: parse_kind(&kind)?,
                root,
            }),
            _ => None,
        };
        Ok(Binding {
            rev: row.0 as u64,
            bound,
        })
    }

    pub(crate) fn previous(conn: &Connection) -> Result<Vec<PreviousBinding>, WsError> {
        let mut stmt = conn.prepare(
            "SELECT workspace_id, copy_id, kind, root, ended_at, ended_by FROM workspace_previous
             ORDER BY seq DESC LIMIT 16",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (ws, copy, kind, root, ended_at, ended_by) = row?;
            out.push(PreviousBinding {
                workspace_id: parse_uuid(&ws)?,
                copy_id: parse_uuid(&copy)?,
                kind: parse_kind(&kind)?,
                root,
                ended_at,
                ended_by: serde_json::from_value(Value::String(ended_by))
                    .map_err(|e| WsError::Internal(e.to_string()))?,
            });
        }
        Ok(out)
    }

    /// Replaces the current binding and moves the old one to `previous` when `ended_by` is set.
    pub(crate) fn commit_binding(
        tx: &Connection,
        new: &Bound,
        ended_by: Option<BindingEnd>,
    ) -> Result<u64, WsError> {
        let current = Self::binding(tx)?;
        let now = now_rfc3339();
        if let (Some(old), Some(end)) = (current.bound.as_ref(), ended_by) {
            if old.copy_id != new.copy_id {
                tx.execute(
                    "DELETE FROM workspace_previous WHERE copy_id = ?1",
                    params![old.copy_id.to_string()],
                )?;
                tx.execute(
                    "INSERT INTO workspace_previous
                         (workspace_id, copy_id, kind, root, ended_at, ended_by)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![
                        old.workspace_id.to_string(),
                        old.copy_id.to_string(),
                        kind_str(old.kind),
                        old.root,
                        now,
                        enum_str(&end),
                    ],
                )?;
            }
        }
        tx.execute(
            "DELETE FROM workspace_previous WHERE copy_id = ?1",
            params![new.copy_id.to_string()],
        )?;
        tx.execute(
            "DELETE FROM workspace_previous WHERE seq NOT IN
                 (SELECT seq FROM workspace_previous ORDER BY seq DESC LIMIT 16)",
            [],
        )?;
        let rev = current.rev + 1;
        tx.execute(
            "UPDATE workspace_binding SET binding_rev = ?1, workspace_id = ?2, copy_id = ?3,
                 kind = ?4, root = ?5, updated_at = ?6 WHERE singleton = 1",
            params![
                rev as i64,
                new.workspace_id.to_string(),
                new.copy_id.to_string(),
                kind_str(new.kind),
                new.root,
                now,
            ],
        )?;
        Ok(rev)
    }

    pub(crate) fn known_workspace(conn: &Connection, workspace_id: Uuid) -> Result<bool, WsError> {
        let id = workspace_id.to_string();
        let current: Option<i64> = conn
            .query_row(
                "SELECT 1 FROM workspace_binding WHERE workspace_id = ?1",
                params![id],
                |r| r.get(0),
            )
            .optional()?;
        if current.is_some() {
            return Ok(true);
        }
        let prev: Option<i64> = conn
            .query_row(
                "SELECT 1 FROM workspace_previous WHERE workspace_id = ?1 LIMIT 1",
                params![id],
                |r| r.get(0),
            )
            .optional()?;
        Ok(prev.is_some())
    }

    pub(crate) fn summary(
        conn: &Connection,
        workspace_id: Uuid,
    ) -> Result<CandidateSummary, WsError> {
        let id = workspace_id.to_string();
        let collections: i64 = conn.query_row(
            "SELECT COUNT(*) FROM doc_collections WHERE workspace_id = ?1",
            params![id],
            |r| r.get(0),
        )?;
        let documents: i64 = conn.query_row(
            "SELECT COUNT(*) FROM doc_documents d JOIN doc_collections c
                 ON c.collection_id = d.collection_id WHERE c.workspace_id = ?1",
            params![id],
            |r| r.get(0),
        )?;
        let revisions: i64 = conn.query_row(
            "SELECT COUNT(*) FROM doc_revisions r JOIN doc_documents d ON d.document_id = r.document_id
                 JOIN doc_collections c ON c.collection_id = d.collection_id
                 WHERE c.workspace_id = ?1",
            params![id],
            |r| r.get(0),
        )?;
        Ok(CandidateSummary {
            collections: collections as u64,
            documents: documents as u64,
            revisions: revisions as u64,
        })
    }

    /// The running relocate or restore, if any.
    pub(crate) fn running_move(
        conn: &Connection,
    ) -> Result<Option<(Uuid, OperationKind)>, WsError> {
        let row: Option<(String, String)> = conn
            .query_row(
                "SELECT operation_id, kind FROM workspace_operations
                 WHERE state = 'running' AND kind IN ('relocate', 'restore')",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        match row {
            Some((id, kind)) => Ok(Some((parse_uuid(&id)?, parse_op_kind(&kind)?))),
            None => Ok(None),
        }
    }

    fn setup_for(conn: &Connection, rev: u64) -> Result<WorkspaceSetup, WsError> {
        if rev >= 1 {
            return Ok(WorkspaceSetup::Complete);
        }
        let projects: i64 =
            conn.query_row("SELECT COUNT(*) FROM fixture_projects", [], |r| r.get(0))?;
        let tasks: i64 = conn.query_row("SELECT COUNT(*) FROM tasks", [], |r| r.get(0))?;
        Ok(if projects == 0 && tasks == 0 {
            WorkspaceSetup::FirstUse
        } else {
            WorkspaceSetup::ExistingProfile
        })
    }

    // ------------------------------------------------------------------ status

    /// `GET /v1/workspace` (section 3.3). Never creates the bound root.
    pub fn status(&self) -> Result<WorkspaceStatus, WsError> {
        self.settle_committed();
        let (binding, previous, setup, running, latest) = self.db(|conn| {
            let binding = Self::binding(conn)?;
            let previous = Self::previous(conn)?;
            let setup = Self::setup_for(conn, binding.rev)?;
            let running = Self::running_move(conn)?;
            let latest = ops::latest_reportable(conn)?;
            Ok((binding, previous, setup, running, latest))
        })?;
        let (state, reason) = match (&binding.bound, running) {
            (None, _) => (WorkspaceState::Unselected, None),
            (Some(_), Some(_)) => (WorkspaceState::Busy, None),
            (Some(b), None) => {
                match fsops::bound_root_reason(&b.root, b.workspace_id, self.profile_id, b.copy_id)
                {
                    None => (WorkspaceState::Ready, None),
                    Some(reason) => (WorkspaceState::Unavailable, Some(reason)),
                }
            }
        };
        let operation: Option<WorkspaceOperation> = latest;
        if let Some(op) = operation.as_ref() {
            if op.state != apollo_core::documents::OperationState::Running {
                let id = op.operation_id.to_string();
                self.db(|conn| {
                    conn.execute(
                        "UPDATE workspace_operations SET seen = 1 WHERE operation_id = ?1",
                        params![id],
                    )?;
                    Ok(())
                })?;
            }
        }
        let bound = binding.bound.as_ref();
        Ok(WorkspaceStatus {
            state,
            workspace_id: bound.map(|b| b.workspace_id),
            copy_id: bound.map(|b| b.copy_id),
            kind: bound.map(|b| b.kind),
            root: bound.map(|b| b.root.clone()),
            binding_rev: binding.rev,
            reason,
            setup,
            portable_default_root: self.portable_root.clone(),
            operation,
            previous,
            checked_at: now_rfc3339(),
            extra: Default::default(),
        })
    }

    /// The bound workspace when it is `ready`, or the typed reason it is not (section 3.4).
    /// Workflow admission's readiness check (documents 3.3): a bound, available workspace with
    /// no relocate or restore running.
    pub fn check_ready_for_workflow(&self) -> Result<(), WsError> {
        let _g = self.guard()?;
        self.require_ready(true).map(|_| ())
    }

    pub(crate) fn require_ready(&self, for_write: bool) -> Result<Bound, WsError> {
        self.settle_committed();
        let (binding, running, setup) = self.db(|conn| {
            let binding = Self::binding(conn)?;
            let running = Self::running_move(conn)?;
            let setup = Self::setup_for(conn, binding.rev)?;
            Ok((binding, running, setup))
        })?;
        let Some(bound) = binding.bound else {
            return Err(WsError::Unselected(setup));
        };
        if let Some((operation_id, kind)) = running {
            if for_write {
                return Err(WsError::Busy { operation_id, kind });
            }
        }
        if let Some(reason) = fsops::bound_root_reason(
            &bound.root,
            bound.workspace_id,
            self.profile_id,
            bound.copy_id,
        ) {
            return Err(WsError::Unavailable {
                workspace_id: bound.workspace_id,
                reason,
            });
        }
        Ok(bound)
    }

    // ------------------------------------------------------------------ validation

    fn project_roots(conn: &Connection) -> Result<Vec<String>, WsError> {
        let mut stmt = conn.prepare(
            "SELECT scope_root FROM fixture_projects WHERE scope_root IS NOT NULL AND scope_root <> ''",
        )?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for r in rows {
            let norm = fsops::normalize(Path::new(&r?));
            // Compare final paths, so a short (8.3) or aliased spelling cannot hide an overlap.
            let canonical = fsops::open_root(&norm)
                .ok()
                .filter(|o| o.exists)
                .map(|o| o.canonical)
                .unwrap_or(norm);
            out.push(canonical);
        }
        Ok(out)
    }

    /// Roots that project and source registration must not overlap (section 2.6): the bound
    /// root, every root in `previous`, and the target of a running or abandoned operation.
    pub fn protected_roots(&self) -> Result<Vec<String>, WsError> {
        self.db(protected_roots_in)
    }
}

/// The roots of section 2.5 rule 5 in reverse, read inside the caller's transaction.
pub(crate) fn protected_roots_in(conn: &Connection) -> Result<Vec<String>, WsError> {
    let mut out = Vec::new();
    if let Some(b) = Workspaces::binding(conn)?.bound {
        out.push(b.root);
    }
    for p in Workspaces::previous(conn)? {
        out.push(p.root);
    }
    let mut stmt = conn.prepare(
        "SELECT target_root FROM workspace_operations
         WHERE state IN ('running', 'abandoned') AND kind IN ('relocate', 'restore')",
    )?;
    for r in stmt.query_map([], |r| r.get::<_, String>(0))? {
        out.push(r?);
    }
    Ok(out)
}

/// Section 2.6: true when `path` equals, contains or sits inside a protected workspace root.
pub(crate) fn overlaps_workspace_in(conn: &Connection, path: &str) -> Result<bool, WsError> {
    let norm = fsops::normalize(Path::new(path));
    Ok(protected_roots_in(conn)?
        .iter()
        .any(|root| fsops::overlaps(&norm, root)))
}

impl Workspaces {
    pub(crate) fn resolve_target(
        &self,
        target: &WorkspaceTarget,
    ) -> Result<(String, WorkspaceKind), CheckReason> {
        match target {
            WorkspaceTarget::PortableDefault => {
                Ok((self.portable_root.clone(), WorkspaceKind::PortableDefault))
            }
            WorkspaceTarget::External { root } => {
                let norm = fsops::classify_lexical(root)?;
                Ok((norm, WorkspaceKind::External))
            }
        }
    }

    /// Section 2.5 rules 1 to 7 (and 8 for [`Purpose::EmptyTarget`]) on the opened target.
    pub(crate) fn validate(
        &self,
        target: &WorkspaceTarget,
        purpose: Purpose,
    ) -> Result<Validated, CheckReason> {
        let (norm, kind) = self.resolve_target(target)?;
        let opened = fsops::open_root(&norm)?;
        let root = opened.canonical.clone();
        let kind = if fsops::normalize(Path::new(&root)).eq_ignore_ascii_case(&self.portable_root) {
            WorkspaceKind::PortableDefault
        } else {
            kind
        };
        if kind == WorkspaceKind::External {
            if fsops::is_same_or_inside(&root, &self.data_root) {
                return Err(CheckReason::InsideProfile);
            }
            if fsops::is_same_or_inside(&self.data_root, &root) {
                return Err(CheckReason::ContainsProfile);
            }
        }
        let (projects, bound) = self
            .db(|conn| Ok((Self::project_roots(conn)?, Self::binding(conn)?.bound)))
            .map_err(|_| CheckReason::Unwritable)?;
        if projects.iter().any(|p| fsops::overlaps(&root, p)) {
            return Err(CheckReason::OverlapsProject);
        }
        if let Some(b) = bound.as_ref() {
            // A folder nested inside or around the bound workspace is never a separate target.
            if !b.root.eq_ignore_ascii_case(&root) && fsops::overlaps(&root, &b.root) {
                return Err(CheckReason::NotEmpty);
            }
        }
        let probe_dir = if opened.exists {
            opened.canonical.clone()
        } else {
            opened.existing_dir.clone()
        };
        if !fsops::probe_writable(&probe_dir) {
            return Err(CheckReason::Unwritable);
        }
        if opened.exists && !fsops::acl_safe(&opened.canonical) {
            return Err(CheckReason::AclUnsafe);
        }
        let content = fsops::root_content(&opened);
        if purpose == Purpose::EmptyTarget && !self.counts_as_empty(&root, &content) {
            return Err(CheckReason::NotEmpty);
        }
        Ok(Validated {
            root,
            kind,
            content,
            free_bytes: fsops::free_bytes(&probe_dir),
        })
    }

    /// Rule 8: absent, empty, an own `pending` marker of an unbound workspace with only its
    /// layout, or an own `staging` marker of an abandoned operation.
    pub(crate) fn counts_as_empty(&self, root: &str, content: &RootContent) -> bool {
        match content {
            RootContent::Absent | RootContent::Empty => true,
            RootContent::Unrecognized => false,
            RootContent::Marker(m) if m.profile_id != self.profile_id => false,
            RootContent::Marker(m) => match m.state {
                MarkerState::Pending => {
                    let known = self
                        .db(|conn| Self::known_workspace(conn, m.workspace_id))
                        .unwrap_or(true);
                    !known && fsops::holds_only_layout(Path::new(root))
                }
                MarkerState::Staging => m.operation_id.is_some_and(|op| {
                    self.db(|conn| ops::operation_state(conn, op))
                        .ok()
                        .flatten()
                        .is_some_and(|s| s == "abandoned")
                }),
                MarkerState::Bound | MarkerState::Retired => false,
            },
        }
    }

    // ------------------------------------------------------------------ check

    /// `POST /v1/workspace/check` (section 4.1). Changes nothing except the probe file.
    pub fn check(&self, target: &WorkspaceTarget) -> Result<WorkspaceCandidate, WsError> {
        let display_root = match target {
            WorkspaceTarget::PortableDefault => self.portable_root.clone(),
            WorkspaceTarget::External { root } => fsops::normalize(Path::new(root)),
        };
        let rejected = |root: String, existing: Existing, reason: CheckReason, ws: Option<Uuid>| {
            WorkspaceCandidate {
                target: target.clone(),
                root,
                verdict: Verdict::Rejected,
                existing,
                workspace_id: ws,
                reason: Some(reason),
                free_bytes: None,
                summary: None,
                extra: Default::default(),
            }
        };
        if let WorkspaceTarget::External { root } = target {
            if !root.as_bytes().get(..3).is_some_and(|b| {
                b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/')
            }) {
                return Err(WsError::RootInvalid(CheckReason::NotLocal));
            }
        }
        let v = match self.validate(target, Purpose::Inspect) {
            Ok(v) => v,
            Err(reason) => return Ok(rejected(display_root, Existing::None, reason, None)),
        };
        let mut candidate = WorkspaceCandidate {
            target: target.clone(),
            root: v.root.clone(),
            verdict: Verdict::Create,
            existing: Existing::None,
            workspace_id: None,
            reason: None,
            free_bytes: v.free_bytes,
            summary: None,
            extra: Default::default(),
        };
        if self.counts_as_empty(&v.root, &v.content) {
            return Ok(candidate);
        }
        match &v.content {
            RootContent::Marker(m) if m.profile_id != self.profile_id => {
                let mut c = rejected(v.root, Existing::Foreign, CheckReason::ForeignProfile, None);
                c.free_bytes = v.free_bytes;
                Ok(c)
            }
            RootContent::Marker(m) => {
                let known = self.db(|conn| Self::known_workspace(conn, m.workspace_id))?;
                let reusable = matches!(
                    m.state,
                    MarkerState::Bound | MarkerState::Retired | MarkerState::Pending
                );
                if known && reusable {
                    candidate.verdict = Verdict::Reuse;
                    candidate.existing = Existing::Own;
                    candidate.workspace_id = Some(m.workspace_id);
                    candidate.summary = Some(self.db(|conn| Self::summary(conn, m.workspace_id))?);
                    Ok(candidate)
                } else if !known {
                    let mut c = rejected(
                        v.root,
                        Existing::Own,
                        CheckReason::UnknownWorkspace,
                        Some(m.workspace_id),
                    );
                    c.free_bytes = v.free_bytes;
                    Ok(c)
                } else {
                    let mut c = rejected(
                        v.root,
                        Existing::Own,
                        CheckReason::NotEmpty,
                        Some(m.workspace_id),
                    );
                    c.free_bytes = v.free_bytes;
                    Ok(c)
                }
            }
            _ => {
                let mut c = rejected(v.root, Existing::Unrecognized, CheckReason::NotEmpty, None);
                c.free_bytes = v.free_bytes;
                Ok(c)
            }
        }
    }

    // ------------------------------------------------------------------ receipts

    pub(crate) fn replay<T: serde::de::DeserializeOwned>(
        conn: &Connection,
        command: &str,
        key: &str,
        payload: &Value,
    ) -> Result<Option<T>, WsError> {
        let row: Option<(String, String)> = conn
            .query_row(
                "SELECT semantic_payload_json, response_json FROM workspace_receipts
                 WHERE command = ?1 AND idempotency_key = ?2",
                params![command, key],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((stored, response)) = row else {
            return Ok(None);
        };
        let stored: Value =
            serde_json::from_str(&stored).map_err(|e| WsError::Internal(e.to_string()))?;
        if &stored != payload {
            return Err(WsError::IdempotencyConflict);
        }
        let mut value: Value =
            serde_json::from_str(&response).map_err(|e| WsError::Internal(e.to_string()))?;
        if let Some(obj) = value.as_object_mut() {
            if obj.contains_key("replayed") {
                obj.insert("replayed".into(), Value::Bool(true));
            }
        }
        serde_json::from_value(value)
            .map(Some)
            .map_err(|e| WsError::Internal(e.to_string()))
    }

    pub(crate) fn save_receipt<T: serde::Serialize>(
        conn: &Connection,
        command: &str,
        key: &str,
        payload: &Value,
        response: &T,
    ) -> Result<(), WsError> {
        conn.execute(
            "INSERT INTO workspace_receipts
                 (command, idempotency_key, semantic_payload_json, response_json, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                command,
                key,
                payload.to_string(),
                serde_json::to_string(response).map_err(|e| WsError::Internal(e.to_string()))?,
                now_rfc3339(),
            ],
        )?;
        Ok(())
    }

    fn check_rev(binding: &Binding, expected: u64) -> Result<(), WsError> {
        if binding.rev != expected {
            return Err(WsError::BindingConflict {
                expected,
                current: binding.rev,
            });
        }
        Ok(())
    }

    /// Whether the bound workspace is `ready` right now.
    fn bound_ready(&self, b: &Bound) -> bool {
        fsops::bound_root_reason(&b.root, b.workspace_id, self.profile_id, b.copy_id).is_none()
    }

    // ------------------------------------------------------------------ select

    /// `POST /v1/workspace/select` (section 4.2).
    pub fn select(&self, key: &str, req: &SelectWorkspace) -> Result<WorkspaceSelection, WsError> {
        let _g = self.guard()?;
        let payload = serde_json::to_value(req).map_err(|e| WsError::Internal(e.to_string()))?;
        if let Some(r) = self.db(|c| Self::replay(c, "workspace_select", key, &payload))? {
            return Ok(r);
        }
        let (binding, running) = self.db(|c| Ok((Self::binding(c)?, Self::running_move(c)?)))?;
        if let Some((operation_id, kind)) = running {
            return Err(WsError::Busy { operation_id, kind });
        }
        Self::check_rev(&binding, req.expected_binding_rev)?;
        let current_ready = binding.bound.as_ref().filter(|b| self.bound_ready(b));
        match req.mode {
            SelectMode::Create => {
                if let Some(b) = current_ready {
                    return Err(WsError::AlreadySelected {
                        workspace_id: b.workspace_id,
                        binding_rev: binding.rev,
                    });
                }
                self.select_create(key, &payload, req, &binding)
            }
            SelectMode::Reuse => {
                self.select_reuse(key, &payload, req, &binding, current_ready.is_some())
            }
        }
    }

    fn select_create(
        &self,
        key: &str,
        payload: &Value,
        req: &SelectWorkspace,
        binding: &Binding,
    ) -> Result<WorkspaceSelection, WsError> {
        let v = self
            .validate(&req.target, Purpose::EmptyTarget)
            .map_err(WsError::RootInvalid)?;
        let root = PathBuf::from(&v.root);
        // An own pending marker of an unbound workspace is completed with the same identity.
        let (workspace_id, copy_id) = match &v.content {
            RootContent::Marker(m) if m.state == MarkerState::Pending => {
                (m.workspace_id, m.copy_id)
            }
            _ => (Uuid::new_v4(), Uuid::new_v4()),
        };
        fsops::create_root(&v.root).map_err(|_| WsError::RootInvalid(CheckReason::Unwritable))?;
        if !fsops::acl_safe(&v.root) {
            return Err(WsError::RootInvalid(CheckReason::AclUnsafe));
        }
        fsops::write_marker(
            &root,
            workspace_id,
            self.profile_id,
            copy_id,
            MarkerState::Pending,
            None,
        )
        .map_err(|_| WsError::RootInvalid(CheckReason::Unwritable))?;
        fsops::create_layout(&root).map_err(|_| WsError::RootInvalid(CheckReason::Unwritable))?;
        let new = Bound {
            workspace_id,
            copy_id,
            kind: v.kind,
            root: v.root.clone(),
        };
        let ended_by = binding.bound.as_ref().map(|_| BindingEnd::StartNew);
        let selection = self.tx(|tx| {
            let rev = Self::commit_binding(tx, &new, ended_by)?;
            docs::create_personal_collections(tx, workspace_id)?;
            let selection = WorkspaceSelection {
                workspace_id,
                copy_id,
                kind: v.kind,
                root: v.root.clone(),
                binding_rev: rev,
                created: true,
                unavailable_revisions: 0,
                replayed: false,
                extra: Default::default(),
            };
            Self::save_receipt(tx, "workspace_select", key, payload, &selection)?;
            Ok(selection)
        })?;
        fsops::write_marker(
            &root,
            workspace_id,
            self.profile_id,
            copy_id,
            MarkerState::Bound,
            None,
        )
        .map_err(io_err("rewrite marker as bound"))?;
        Ok(selection)
    }

    fn select_reuse(
        &self,
        key: &str,
        payload: &Value,
        req: &SelectWorkspace,
        binding: &Binding,
        current_ready: bool,
    ) -> Result<WorkspaceSelection, WsError> {
        let v = self
            .validate(&req.target, Purpose::Inspect)
            .map_err(WsError::RootInvalid)?;
        let marker: WorkspaceMarker = match &v.content {
            RootContent::Marker(m) => m.clone(),
            RootContent::Absent => return Err(WsError::RootInvalid(CheckReason::NotDirectory)),
            _ => return Err(WsError::Mismatch("none")),
        };
        if marker.profile_id != self.profile_id {
            return Err(WsError::Foreign);
        }
        match marker.state {
            MarkerState::Staging => return Err(WsError::Mismatch("staging")),
            MarkerState::Pending | MarkerState::Bound | MarkerState::Retired => {}
        }
        let known = self.db(|c| Self::known_workspace(c, marker.workspace_id))?;
        if !known {
            return Err(WsError::Mismatch("unknown_workspace"));
        }
        if let Some(b) = binding.bound.as_ref() {
            if current_ready && b.workspace_id == marker.workspace_id {
                return Err(WsError::AlreadySelected {
                    workspace_id: b.workspace_id,
                    binding_rev: binding.rev,
                });
            }
        }
        let root = PathBuf::from(&v.root);
        let unavailable = docs::count_unavailable_objects(self, marker.workspace_id, &root)?;
        let copy_id = Uuid::new_v4();
        fsops::write_marker(
            &root,
            marker.workspace_id,
            self.profile_id,
            copy_id,
            MarkerState::Pending,
            None,
        )
        .map_err(|_| WsError::RootInvalid(CheckReason::Unwritable))?;
        let new = Bound {
            workspace_id: marker.workspace_id,
            copy_id,
            kind: v.kind,
            root: v.root.clone(),
        };
        let selection = self.tx(|tx| {
            let rev = Self::commit_binding(tx, &new, Some(BindingEnd::Reuse))?;
            let selection = WorkspaceSelection {
                workspace_id: marker.workspace_id,
                copy_id,
                kind: v.kind,
                root: v.root.clone(),
                binding_rev: rev,
                created: false,
                unavailable_revisions: unavailable,
                replayed: false,
                extra: Default::default(),
            };
            Self::save_receipt(tx, "workspace_select", key, payload, &selection)?;
            Ok(selection)
        })?;
        fsops::write_marker(
            &root,
            marker.workspace_id,
            self.profile_id,
            copy_id,
            MarkerState::Bound,
            None,
        )
        .map_err(io_err("rewrite marker as bound"))?;
        Ok(selection)
    }

    // ------------------------------------------------------------------ locate

    /// `POST /v1/workspace/locate` (section 4.4). Keeps the `copy_id`.
    pub fn locate(&self, key: &str, req: &LocateWorkspace) -> Result<WorkspaceSelection, WsError> {
        let _g = self.guard()?;
        let payload = serde_json::to_value(req).map_err(|e| WsError::Internal(e.to_string()))?;
        if let Some(r) = self.db(|c| Self::replay(c, "workspace_locate", key, &payload))? {
            return Ok(r);
        }
        let (binding, running, setup) = self.db(|c| {
            let b = Self::binding(c)?;
            let setup = Self::setup_for(c, b.rev)?;
            Ok((b, Self::running_move(c)?, setup))
        })?;
        if let Some((operation_id, kind)) = running {
            return Err(WsError::Busy { operation_id, kind });
        }
        Self::check_rev(&binding, req.expected_binding_rev)?;
        let Some(bound) = binding.bound.clone() else {
            return Err(WsError::Unselected(setup));
        };
        match fsops::bound_root_reason(
            &bound.root,
            bound.workspace_id,
            self.profile_id,
            bound.copy_id,
        ) {
            None => {
                return Err(WsError::AlreadySelected {
                    workspace_id: bound.workspace_id,
                    binding_rev: binding.rev,
                })
            }
            Some(
                UnavailableReason::Missing
                | UnavailableReason::MarkerMissing
                | UnavailableReason::MarkerMismatch,
            ) => {}
            Some(reason) => {
                return Err(WsError::Unavailable {
                    workspace_id: bound.workspace_id,
                    reason,
                })
            }
        }
        let target = WorkspaceTarget::External {
            root: req.root.clone(),
        };
        let v = self
            .validate(&target, Purpose::Inspect)
            .map_err(WsError::RootInvalid)?;
        let found = match &v.content {
            RootContent::Marker(m) => {
                if m.profile_id != self.profile_id {
                    Some("foreign")
                } else if m.workspace_id != bound.workspace_id {
                    let known = self.db(|c| Self::known_workspace(c, m.workspace_id))?;
                    Some(if known {
                        "other_workspace"
                    } else {
                        "unknown_workspace"
                    })
                } else {
                    match m.state {
                        MarkerState::Pending => Some("pending"),
                        MarkerState::Staging => Some("staging"),
                        MarkerState::Retired => Some("retired"),
                        MarkerState::Bound if m.copy_id != bound.copy_id => Some("other_copy"),
                        MarkerState::Bound => None,
                    }
                }
            }
            _ => Some("none"),
        };
        if let Some(found) = found {
            return Err(WsError::Mismatch(found));
        }
        let new = Bound {
            workspace_id: bound.workspace_id,
            copy_id: bound.copy_id,
            kind: v.kind,
            root: v.root.clone(),
        };
        self.tx(|tx| {
            let rev = Self::commit_binding(tx, &new, None)?;
            let selection = WorkspaceSelection {
                workspace_id: new.workspace_id,
                copy_id: new.copy_id,
                kind: new.kind,
                root: new.root.clone(),
                binding_rev: rev,
                created: false,
                unavailable_revisions: 0,
                replayed: false,
                extra: Default::default(),
            };
            Self::save_receipt(tx, "workspace_locate", key, &payload, &selection)?;
            Ok(selection)
        })
    }

    // ------------------------------------------------------------------ recovery

    /// Start-up recovery under the owner lock, before the service accepts mutations: ends
    /// unfinished operations, completes committed marker rewrites, completes a committed select
    /// whose marker is still `pending`, and settles document working files (sections 4.5, 4.6
    /// and 6.3).
    pub fn recover_on_startup(&self) -> Result<(), WsError> {
        let _g = self.guard()?;
        ops::recover(self)?;
        let binding = self.db(Self::binding)?;
        if let Some(b) = binding.bound {
            let root = Path::new(&b.root);
            if let Some(m) = fsops::read_marker(root) {
                if m.profile_id == self.profile_id
                    && m.workspace_id == b.workspace_id
                    && m.copy_id == b.copy_id
                    && m.state == MarkerState::Pending
                {
                    fsops::write_marker(
                        root,
                        b.workspace_id,
                        self.profile_id,
                        b.copy_id,
                        MarkerState::Bound,
                        None,
                    )
                    .map_err(io_err("complete pending marker"))?;
                }
            }
            if self.bound_ready(&b) {
                docs::startup_settle(self, &b)?;
            }
        }
        Ok(())
    }
}

pub(crate) fn parse_uuid(s: &str) -> Result<Uuid, WsError> {
    Uuid::parse_str(s).map_err(|e| WsError::Internal(format!("stored uuid: {e}")))
}

pub(crate) fn parse_kind(s: &str) -> Result<WorkspaceKind, WsError> {
    serde_json::from_value(Value::String(s.into())).map_err(|e| WsError::Internal(e.to_string()))
}

pub(crate) fn parse_op_kind(s: &str) -> Result<OperationKind, WsError> {
    serde_json::from_value(Value::String(s.into())).map_err(|e| WsError::Internal(e.to_string()))
}

pub(crate) fn kind_str(kind: WorkspaceKind) -> &'static str {
    match kind {
        WorkspaceKind::PortableDefault => "portable_default",
        WorkspaceKind::External => "external",
    }
}

pub(crate) fn enum_str<T: serde::Serialize>(value: &T) -> String {
    match serde_json::to_value(value) {
        Ok(Value::String(s)) => s,
        _ => String::new(),
    }
}
