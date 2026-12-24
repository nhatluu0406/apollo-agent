//! Relocate, backup and restore operations with cancellation and start-up recovery
//! (documents contract sections 4.5, 4.6 and 5).

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use apollo_core::documents::{
    BackupManifest, BackupPlan, BackupPlanRequest, BindingEnd, CheckReason, CreateBackup, Creator,
    MarkerState, OperationError, OperationErrorCode, OperationKind, OperationPhase,
    OperationProgress, OperationState, RelocateWorkspace, RestoreWorkspace, WorkspaceKind,
    WorkspaceOperation,
};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use super::docs::{self, MEDIA_TYPE};
use super::fsops::{self, now_rfc3339, sha256_hex};
use super::{
    enum_str, kind_str, parse_kind, parse_op_kind, parse_uuid, Bound, Purpose, Workspaces, WsError,
};

pub const BACKUP_FORMAT: &str = "apollo.workspace-backup";
pub const MANIFEST_NAME: &str = "manifest.json";
pub const METADATA_NAME: &str = "metadata.json";
const PLAN_TTL_SECS: i64 = 600;

/// Serializes the post-commit steps of an operation between its worker and the readers that
/// complete them, so a marker is never rewritten twice at once.
static POST_COMMIT: std::sync::Mutex<()> = std::sync::Mutex::new(());

// ---------------------------------------------------------------------- rows

pub(crate) fn operation_state(conn: &Connection, id: Uuid) -> Result<Option<String>, WsError> {
    Ok(conn
        .query_row(
            "SELECT state FROM workspace_operations WHERE operation_id = ?1",
            params![id.to_string()],
            |r| r.get(0),
        )
        .optional()?)
}

const OP_COLS: &str = "operation_id, kind, state, phase, workspace_id, source_root, target_root,
     started_at, finished_at, bytes_done, bytes_total, objects_done, objects_total, error_code";

fn op_from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<OpTuple> {
    Ok(OpTuple {
        id: r.get(0)?,
        kind: r.get(1)?,
        state: r.get(2)?,
        phase: r.get(3)?,
        workspace_id: r.get(4)?,
        source_root: r.get(5)?,
        target_root: r.get(6)?,
        started_at: r.get(7)?,
        finished_at: r.get(8)?,
        progress: [r.get(9)?, r.get(10)?, r.get(11)?, r.get(12)?],
        error: r.get(13)?,
    })
}

struct OpTuple {
    id: String,
    kind: String,
    state: String,
    phase: String,
    workspace_id: String,
    source_root: Option<String>,
    target_root: String,
    started_at: String,
    finished_at: Option<String>,
    progress: [i64; 4],
    error: Option<String>,
}

fn de_enum<T: serde::de::DeserializeOwned>(s: &str) -> Result<T, WsError> {
    serde_json::from_value(Value::String(s.into())).map_err(|e| WsError::Internal(e.to_string()))
}

fn op_wire(t: OpTuple) -> Result<WorkspaceOperation, WsError> {
    let state: OperationState = de_enum(&t.state)?;
    let phase: OperationPhase = de_enum(&t.phase)?;
    Ok(WorkspaceOperation {
        operation_id: parse_uuid(&t.id)?,
        kind: parse_op_kind(&t.kind)?,
        state,
        phase,
        workspace_id: parse_uuid(&t.workspace_id)?,
        source_root: t.source_root,
        target_root: t.target_root,
        started_at: t.started_at,
        finished_at: t.finished_at,
        progress: OperationProgress {
            bytes_done: t.progress[0] as u64,
            bytes_total: t.progress[1] as u64,
            objects_done: t.progress[2] as u64,
            objects_total: t.progress[3] as u64,
        },
        cancellable: state == OperationState::Running
            && matches!(phase, OperationPhase::Copying | OperationPhase::Verifying),
        error: t
            .error
            .as_deref()
            .map(|c| de_enum::<OperationErrorCode>(c).map(|code| OperationError { code }))
            .transpose()?,
        extra: Default::default(),
    })
}

pub(crate) fn load_op(conn: &Connection, id: Uuid) -> Result<Option<WorkspaceOperation>, WsError> {
    conn.query_row(
        &format!("SELECT {OP_COLS} FROM workspace_operations WHERE operation_id = ?1"),
        params![id.to_string()],
        op_from_row,
    )
    .optional()?
    .map(op_wire)
    .transpose()
}

/// The latest operation that is running or that ended without being seen by a status read.
pub(crate) fn latest_reportable(conn: &Connection) -> Result<Option<WorkspaceOperation>, WsError> {
    conn.query_row(
        &format!(
            "SELECT {OP_COLS} FROM workspace_operations WHERE state = 'running' OR seen = 0
             ORDER BY (state = 'running') DESC, rowid DESC LIMIT 1"
        ),
        [],
        op_from_row,
    )
    .optional()?
    .map(op_wire)
    .transpose()
}

#[allow(clippy::too_many_arguments)]
fn insert_op(
    conn: &Connection,
    id: Uuid,
    kind: OperationKind,
    workspace_id: Uuid,
    source_root: Option<&str>,
    target_root: &str,
    target_kind: WorkspaceKind,
    new_copy: Option<Uuid>,
    old: Option<&Bound>,
    detail: &Value,
) -> Result<(), WsError> {
    conn.execute(
        "INSERT INTO workspace_operations (operation_id, kind, state, phase, workspace_id, source_root,
             target_root, target_kind, new_copy_id, started_at, old_copy_id, old_root, detail_json)
         VALUES (?1, ?2, 'running', 'copying', ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        params![
            id.to_string(),
            enum_str(&kind),
            workspace_id.to_string(),
            source_root,
            target_root,
            kind_str(target_kind),
            new_copy.map(|c| c.to_string()),
            now_rfc3339(),
            old.map(|b| b.copy_id.to_string()),
            old.map(|b| b.root.clone()),
            detail.to_string(),
        ],
    )
    .map_err(|e| match e {
        rusqlite::Error::SqliteFailure(f, _) if f.code == rusqlite::ErrorCode::ConstraintViolation => {
            WsError::Internal("another workspace operation is running".into())
        }
        other => other.into(),
    })?;
    Ok(())
}

fn end_op(
    conn: &Connection,
    id: Uuid,
    state: OperationState,
    error: Option<OperationErrorCode>,
) -> Result<(), WsError> {
    conn.execute(
        "UPDATE workspace_operations SET state = ?2, finished_at = ?3, error_code = ?4, seen = 0
         WHERE operation_id = ?1 AND state = 'running'",
        params![
            id.to_string(),
            enum_str(&state),
            now_rfc3339(),
            error.map(|e| enum_str(&e))
        ],
    )?;
    Ok(())
}

// ---------------------------------------------------------------------- backup metadata

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ExportCollection {
    pub collection_id: Uuid,
    pub kind: String,
    pub role: String,
    pub project_id: Option<String>,
    pub path: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ExportDocument {
    pub document_id: Uuid,
    pub collection_id: Uuid,
    pub slug: String,
    pub path: String,
    pub aliases: Vec<String>,
    pub state: String,
    pub head_revision: u64,
    pub head_sha256: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ExportRevision {
    pub document_id: Uuid,
    pub revision: u64,
    pub parent_revision: Option<u64>,
    pub restored_from: Option<u64>,
    pub sha256: String,
    pub byte_length: u64,
    pub media_type: String,
    pub creator: Value,
    pub sections: Value,
    pub evidence: Value,
    pub template: Option<Value>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ExportEdge {
    pub document_id: Uuid,
    pub revision: u64,
    pub seq: i64,
    pub target: Value,
    pub target_document_id: Option<Uuid>,
    pub edge: String,
    pub anchor: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct MetadataExport {
    pub workspace_id: Uuid,
    pub collections: Vec<ExportCollection>,
    pub documents: Vec<ExportDocument>,
    pub revisions: Vec<ExportRevision>,
    pub edges: Vec<ExportEdge>,
}

fn export_metadata(conn: &Connection, workspace_id: Uuid) -> Result<MetadataExport, WsError> {
    let ws = workspace_id.to_string();
    let mut collections = Vec::new();
    let mut stmt = conn.prepare(
        "SELECT collection_id, kind, role, project_id, path, created_at FROM doc_collections
         WHERE workspace_id = ?1 ORDER BY collection_id",
    )?;
    for r in stmt.query_map(params![ws], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get(1)?,
            r.get(2)?,
            r.get(3)?,
            r.get(4)?,
            r.get(5)?,
        ))
    })? {
        let (id, kind, role, project_id, path, created_at) = r?;
        collections.push(ExportCollection {
            collection_id: parse_uuid(&id)?,
            kind,
            role,
            project_id,
            path,
            created_at,
        });
    }
    let mut documents = Vec::new();
    let mut stmt = conn.prepare(
        "SELECT d.document_id, d.collection_id, d.slug, d.path, d.aliases_json, d.state, d.head_revision,
             d.head_sha256, d.created_at, d.updated_at
         FROM doc_documents d JOIN doc_collections c ON c.collection_id = d.collection_id
         WHERE c.workspace_id = ?1 ORDER BY d.document_id",
    )?;
    for r in stmt.query_map(params![ws], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get(2)?,
            r.get(3)?,
            r.get::<_, String>(4)?,
            r.get(5)?,
            r.get::<_, i64>(6)?,
            r.get(7)?,
            r.get(8)?,
            r.get(9)?,
        ))
    })? {
        let t = r?;
        documents.push(ExportDocument {
            document_id: parse_uuid(&t.0)?,
            collection_id: parse_uuid(&t.1)?,
            slug: t.2,
            path: t.3,
            aliases: serde_json::from_str(&t.4).map_err(|e| WsError::Internal(e.to_string()))?,
            state: t.5,
            head_revision: t.6 as u64,
            head_sha256: t.7,
            created_at: t.8,
            updated_at: t.9,
        });
    }
    let mut revisions = Vec::new();
    let mut stmt = conn.prepare(
        "SELECT r.document_id, r.revision, r.parent_revision, r.restored_from, r.sha256, r.byte_length,
             r.media_type, r.creator_json, r.sections_json, r.evidence_json, r.template_json, r.created_at
         FROM doc_revisions r JOIN doc_documents d ON d.document_id = r.document_id
         JOIN doc_collections c ON c.collection_id = d.collection_id
         WHERE c.workspace_id = ?1 ORDER BY r.document_id, r.revision",
    )?;
    for r in stmt.query_map(params![ws], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, i64>(1)?,
            r.get::<_, Option<i64>>(2)?,
            r.get::<_, Option<i64>>(3)?,
            r.get::<_, String>(4)?,
            r.get::<_, i64>(5)?,
            r.get::<_, String>(6)?,
            r.get::<_, String>(7)?,
            r.get::<_, String>(8)?,
            r.get::<_, String>(9)?,
            r.get::<_, Option<String>>(10)?,
            r.get::<_, String>(11)?,
        ))
    })? {
        let t = r?;
        let j = |s: &str| {
            serde_json::from_str::<Value>(s).map_err(|e| WsError::Internal(e.to_string()))
        };
        revisions.push(ExportRevision {
            document_id: parse_uuid(&t.0)?,
            revision: t.1 as u64,
            parent_revision: t.2.map(|v| v as u64),
            restored_from: t.3.map(|v| v as u64),
            sha256: t.4,
            byte_length: t.5 as u64,
            media_type: t.6,
            creator: j(&t.7)?,
            sections: j(&t.8)?,
            evidence: j(&t.9)?,
            template: t.10.as_deref().map(j).transpose()?,
            created_at: t.11,
        });
    }
    let mut edges = Vec::new();
    let mut stmt = conn.prepare(
        "SELECT e.document_id, e.revision, e.seq, e.target_json, e.target_document_id, e.edge, e.anchor
         FROM doc_edges e JOIN doc_documents d ON d.document_id = e.document_id
         JOIN doc_collections c ON c.collection_id = d.collection_id
         WHERE c.workspace_id = ?1 ORDER BY e.document_id, e.revision, e.seq",
    )?;
    for r in stmt.query_map(params![ws], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, i64>(1)?,
            r.get::<_, i64>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, Option<String>>(4)?,
            r.get::<_, String>(5)?,
            r.get::<_, Option<String>>(6)?,
        ))
    })? {
        let t = r?;
        edges.push(ExportEdge {
            document_id: parse_uuid(&t.0)?,
            revision: t.1 as u64,
            seq: t.2,
            target: serde_json::from_str(&t.3).map_err(|e| WsError::Internal(e.to_string()))?,
            target_document_id: t.4.as_deref().map(parse_uuid).transpose()?,
            edge: t.5,
            anchor: t.6,
        });
    }
    Ok(MetadataExport {
        workspace_id,
        collections,
        documents,
        revisions,
        edges,
    })
}

fn objects_digest(objects: &BTreeSet<String>) -> String {
    let mut text = String::new();
    for o in objects {
        text.push_str(o);
        text.push('\n');
    }
    sha256_hex(text.as_bytes())
}

/// Exact-identity divergence check (section 5.3 step 4): a `(document_id, revision)` present on
/// both sides with different digests.
fn diverged(conn: &Connection, meta: &MetadataExport) -> Result<bool, WsError> {
    for r in &meta.revisions {
        let stored: Option<String> = conn
            .query_row(
                "SELECT sha256 FROM doc_revisions WHERE document_id = ?1 AND revision = ?2",
                params![r.document_id.to_string(), r.revision as i64],
                |row| row.get(0),
            )
            .optional()?;
        if stored.is_some_and(|s| s != r.sha256) {
            return Ok(true);
        }
    }
    // A collection or document identity that the store assigns to another workspace also diverges.
    for c in &meta.collections {
        let ws: Option<String> = conn
            .query_row(
                "SELECT workspace_id FROM doc_collections WHERE collection_id = ?1",
                params![c.collection_id.to_string()],
                |row| row.get(0),
            )
            .optional()?;
        if ws.is_some_and(|w| w != meta.workspace_id.to_string()) {
            return Ok(true);
        }
    }
    Ok(false)
}

// ---------------------------------------------------------------------- work items

#[derive(Debug, Clone)]
pub(crate) struct WorkingFile {
    pub(crate) rel: String,
    pub(crate) sha256: String,
}

fn working_rel(collection_path: &str, doc_path: &str) -> String {
    format!("{collection_path}/{doc_path}")
}

pub(crate) fn rel_to_path(base: &Path, rel: &str) -> PathBuf {
    let mut p = base.to_path_buf();
    for part in rel.split('/') {
        p.push(part);
    }
    p
}

pub(crate) fn working_files(
    conn: &Connection,
    workspace_id: Uuid,
) -> Result<Vec<WorkingFile>, WsError> {
    let mut stmt = conn.prepare(
        "SELECT c.path, d.path, d.head_sha256 FROM doc_documents d
         JOIN doc_collections c ON c.collection_id = d.collection_id
         WHERE c.workspace_id = ?1 AND d.state = 'active' ORDER BY c.path, d.path",
    )?;
    let mut out = Vec::new();
    for r in stmt.query_map(params![workspace_id.to_string()], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
        ))
    })? {
        let (c, d, sha) = r?;
        out.push(WorkingFile {
            rel: working_rel(&c, &d),
            sha256: sha,
        });
    }
    Ok(out)
}

enum Step {
    Continue,
    Cancelled,
}

impl Workspaces {
    fn cancel_flag(&self, id: Uuid) -> Arc<AtomicBool> {
        let mut map = self.cancels.lock().unwrap_or_else(|p| p.into_inner());
        Arc::clone(
            map.entry(id)
                .or_insert_with(|| Arc::new(AtomicBool::new(false))),
        )
    }

    fn progress(&self, id: Uuid, bytes_done: u64, objects_done: u64) -> Result<(), WsError> {
        self.db(|c| {
            c.execute(
                "UPDATE workspace_operations SET bytes_done = ?2, objects_done = ?3 WHERE operation_id = ?1",
                params![id.to_string(), bytes_done as i64, objects_done as i64],
            )?;
            Ok(())
        })
    }

    fn phase(&self, id: Uuid, phase: OperationPhase) -> Result<(), WsError> {
        self.db(|c| {
            c.execute(
                "UPDATE workspace_operations SET phase = ?2 WHERE operation_id = ?1 AND state = 'running'",
                params![id.to_string(), enum_str(&phase)],
            )?;
            Ok(())
        })
    }

    fn totals(&self, id: Uuid, bytes: u64, objects: u64) -> Result<(), WsError> {
        self.db(|c| {
            c.execute(
                "UPDATE workspace_operations SET bytes_total = ?2, objects_total = ?3 WHERE operation_id = ?1",
                params![id.to_string(), bytes as i64, objects as i64],
            )?;
            Ok(())
        })
    }

    fn step(&self, _id: Uuid, flag: &AtomicBool) -> Step {
        if flag.load(Ordering::SeqCst) {
            Step::Cancelled
        } else {
            Step::Continue
        }
    }

    fn fail(&self, id: Uuid, code: OperationErrorCode) {
        let _ = self.db(|c| end_op(c, id, OperationState::Failed, Some(code)));
    }

    fn cancelled(&self, id: Uuid) {
        let _ = self.db(|c| end_op(c, id, OperationState::Cancelled, None));
    }

    pub fn operation(&self, id: Uuid) -> Result<WorkspaceOperation, WsError> {
        self.settle_committed();
        self.db(|c| load_op(c, id))?
            .ok_or_else(|| WsError::NotFound("operation not found".into()))
    }

    /// `POST /v1/workspace/operations/{operation_id}/cancel`.
    pub fn cancel(&self, id: Uuid) -> Result<WorkspaceOperation, WsError> {
        let op = self.operation(id)?;
        match op.state {
            OperationState::Committed => return Err(WsError::OperationCommitted(id)),
            OperationState::Running => {}
            _ => return Ok(op),
        }
        let accepted = self.db(|c| {
            Ok(c.execute(
                "UPDATE workspace_operations SET cancel_requested = 1
                 WHERE operation_id = ?1 AND state = 'running' AND phase IN ('copying', 'verifying')",
                params![id.to_string()],
            )?)
        })?;
        if accepted == 0 {
            return match self.operation(id)?.state {
                OperationState::Running | OperationState::Committed => {
                    Err(WsError::OperationCommitted(id))
                }
                _ => self.operation(id),
            };
        }
        self.cancel_flag(id).store(true, Ordering::SeqCst);
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            let op = self.operation(id)?;
            if op.state != OperationState::Running || std::time::Instant::now() > deadline {
                if op.state == OperationState::Committed {
                    return Err(WsError::OperationCommitted(id));
                }
                return Ok(op);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn replay_op(
        &self,
        command: &str,
        key: &str,
        payload: &Value,
    ) -> Result<Option<WorkspaceOperation>, WsError> {
        let stored: Option<Value> = self.db(|c| Self::replay(c, command, key, payload))?;
        match stored {
            Some(v) => {
                let id = v
                    .get("operation_id")
                    .and_then(Value::as_str)
                    .and_then(|s| Uuid::parse_str(s).ok())
                    .ok_or_else(|| WsError::Internal("stored operation receipt".into()))?;
                self.operation(id).map(Some)
            }
            None => Ok(None),
        }
    }

    // ------------------------------------------------------------------ relocate

    /// `POST /v1/workspace/relocate` (section 4.5).
    pub fn relocate(
        self: &Arc<Self>,
        key: &str,
        req: &RelocateWorkspace,
    ) -> Result<WorkspaceOperation, WsError> {
        let _g = self.guard()?;
        let payload = serde_json::to_value(req).map_err(|e| WsError::Internal(e.to_string()))?;
        if let Some(op) = self.replay_op("workspace_relocate", key, &payload)? {
            return Ok(op);
        }
        let (binding, running) = self.db(|c| Ok((Self::binding(c)?, Self::running_move(c)?)))?;
        if let Some((operation_id, kind)) = running {
            return Err(WsError::Busy { operation_id, kind });
        }
        if binding.rev != req.expected_binding_rev {
            return Err(WsError::BindingConflict {
                expected: req.expected_binding_rev,
                current: binding.rev,
            });
        }
        let source = self.require_ready(true)?;
        let v = self
            .validate(&req.target, Purpose::EmptyTarget)
            .map_err(WsError::RootInvalid)?;
        let id = Uuid::new_v4();
        let new_copy = Uuid::new_v4();
        let target = PathBuf::from(&v.root);
        fsops::create_root(&v.root).map_err(|_| WsError::RootInvalid(CheckReason::Unwritable))?;
        if !fsops::acl_safe(&v.root) {
            return Err(WsError::RootInvalid(CheckReason::AclUnsafe));
        }
        fsops::write_marker(
            &target,
            source.workspace_id,
            self.profile_id,
            new_copy,
            MarkerState::Staging,
            Some(id),
        )
        .map_err(|_| WsError::RootInvalid(CheckReason::Unwritable))?;
        fsops::create_layout(&target).map_err(|_| WsError::RootInvalid(CheckReason::Unwritable))?;
        let op = self.tx(|tx| {
            insert_op(
                tx,
                id,
                OperationKind::Relocate,
                source.workspace_id,
                Some(&source.root),
                &v.root,
                v.kind,
                Some(new_copy),
                Some(&source),
                &json!({}),
            )?;
            let op =
                load_op(tx, id)?.ok_or_else(|| WsError::Internal("operation missing".into()))?;
            Self::save_receipt(tx, "workspace_relocate", key, &payload, &op)?;
            Ok(op)
        })?;
        let me = Arc::clone(self);
        let kind = v.kind;
        std::thread::spawn(move || me.run_relocate(id, source, target, new_copy, kind));
        Ok(op)
    }

    fn run_relocate(
        &self,
        id: Uuid,
        source: Bound,
        target: PathBuf,
        new_copy: Uuid,
        kind: WorkspaceKind,
    ) {
        let flag = self.cancel_flag(id);
        let src = PathBuf::from(&source.root);
        // External edits are recorded before the copy, so working files match their heads.
        type Prepared = (Vec<(String, u64)>, Vec<WorkingFile>);
        let prepared = (|| -> Result<Prepared, WsError> {
            let _g = self.guard()?;
            self.detect_all(&source)?;
            self.db(|c| {
                Ok((
                    docs::objects_of_workspace(c, source.workspace_id)?,
                    working_files(c, source.workspace_id)?,
                ))
            })
        })();
        let Ok((objects, files)) = prepared else {
            self.fail(id, OperationErrorCode::SourceUnavailable);
            return;
        };
        let total_bytes: u64 = objects.iter().map(|o| o.1).sum();
        let _ = self.totals(id, total_bytes, (objects.len() + files.len()) as u64);
        let mut bytes_done = 0;
        let mut done = 0u64;
        for (sha, len) in &objects {
            if let Step::Cancelled = self.step(id, &flag) {
                return self.cancelled(id);
            }
            let from = fsops::object_path(&src, sha);
            if !from.is_file() {
                return self.fail(id, OperationErrorCode::ObjectMissing);
            }
            match fsops::copy_file_hashed(&from, &fsops::object_path(&target, sha)) {
                Ok(d) if &d == sha => {}
                Ok(_) => return self.fail(id, OperationErrorCode::DigestMismatch),
                Err(_) => return self.fail(id, OperationErrorCode::TargetUnwritable),
            }
            bytes_done += len;
            done += 1;
            let _ = self.progress(id, bytes_done, done);
            if let Some(h) = &self.hook {
                h.after_copy_item(id, done);
            }
        }
        for f in &files {
            if let Step::Cancelled = self.step(id, &flag) {
                return self.cancelled(id);
            }
            let from = rel_to_path(&src, &f.rel);
            if from.is_file()
                && fsops::copy_file_hashed(&from, &rel_to_path(&target, &f.rel)).is_err()
            {
                return self.fail(id, OperationErrorCode::TargetUnwritable);
            }
            done += 1;
            let _ = self.progress(id, bytes_done, done);
            if let Some(h) = &self.hook {
                h.after_copy_item(id, done);
            }
        }
        let _ = self.phase(id, OperationPhase::Verifying);
        for (sha, _) in &objects {
            if let Step::Cancelled = self.step(id, &flag) {
                return self.cancelled(id);
            }
            if !fsops::object_ok(&target, sha) {
                let code = if fsops::object_path(&target, sha).exists() {
                    OperationErrorCode::DigestMismatch
                } else {
                    OperationErrorCode::ObjectMissing
                };
                return self.fail(id, code);
            }
        }
        for f in &files {
            let p = rel_to_path(&target, &f.rel);
            if p.is_file() && fsops::hash_file(&p).as_deref() != Some(f.sha256.as_str()) {
                return self.fail(id, OperationErrorCode::DigestMismatch);
            }
        }
        if let Some(h) = &self.hook {
            h.before_switch(id);
        }
        let new = Bound {
            workspace_id: source.workspace_id,
            copy_id: new_copy,
            kind,
            root: fsops::normalize(&target),
        };
        let switched = self.tx(|tx| {
            let cancel: i64 = tx.query_row(
                "SELECT cancel_requested FROM workspace_operations WHERE operation_id = ?1",
                params![id.to_string()],
                |r| r.get(0),
            )?;
            if cancel == 1 {
                end_op(tx, id, OperationState::Cancelled, None)?;
                return Ok(false);
            }
            Self::commit_binding(tx, &new, Some(BindingEnd::Relocate))?;
            tx.execute(
                "UPDATE workspace_operations SET state = 'committed', phase = 'done', finished_at = ?2,
                     markers_pending = 1, seen = 0 WHERE operation_id = ?1",
                params![id.to_string(), now_rfc3339()],
            )?;
            Ok(true)
        });
        match switched {
            Ok(true) => {
                let _ = self.finish_markers(id);
            }
            Ok(false) => {}
            Err(_) => self.fail(id, OperationErrorCode::TargetUnwritable),
        }
    }

    /// Completes the post-commit steps of every committed operation. A reader calls it before it
    /// reports state, so `committed` is never observed before the target is bound on disk.
    pub(crate) fn settle_committed(&self) {
        let pending: Result<Vec<String>, WsError> = self.db(|c| {
            let mut stmt = c.prepare(
                "SELECT operation_id FROM workspace_operations WHERE markers_pending = 1",
            )?;
            let ids = stmt
                .query_map([], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(ids)
        });
        for id in pending.unwrap_or_default() {
            if let Ok(id) = parse_uuid(&id) {
                let _ = self.finish_markers(id);
            }
        }
    }

    /// The post-commit steps of a committed operation, idempotent and safe to repeat after a
    /// restart: a restore writes the working files recorded in the switch transaction, then the
    /// target becomes `bound` and a relocate source becomes `retired`.
    #[allow(clippy::type_complexity)]
    fn finish_markers(&self, id: Uuid) -> Result<(), WsError> {
        let _serial = POST_COMMIT.lock().unwrap_or_else(|e| e.into_inner());
        let rewrites: Option<Option<String>> = self.db(|c| {
            Ok(c.query_row(
                "SELECT rewrites_json FROM workspace_operations WHERE operation_id = ?1 AND markers_pending = 1",
                params![id.to_string()],
                |r| r.get(0),
            )
            .optional()?)
        })?;
        let Some(rewrites) = rewrites else {
            return Ok(());
        };
        let rewrites: Vec<(String, String)> = match rewrites {
            Some(json) => {
                serde_json::from_str(&json).map_err(|e| WsError::Internal(e.to_string()))?
            }
            None => Vec::new(),
        };
        let row: Option<(
            String,
            String,
            Option<String>,
            String,
            Option<String>,
            Option<String>,
        )> = self.db(|c| {
            Ok(c.query_row(
                "SELECT kind, workspace_id, new_copy_id, target_root, old_root, old_copy_id
                 FROM workspace_operations WHERE operation_id = ?1 AND markers_pending = 1",
                params![id.to_string()],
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
            .optional()?)
        })?;
        let Some((kind, ws, new_copy, target, old_root, old_copy)) = row else {
            return Ok(());
        };
        for (rel, sha) in &rewrites {
            let dest = rel_to_path(Path::new(&target), rel);
            if fsops::hash_file(&dest).as_deref() == Some(sha.as_str()) {
                continue;
            }
            let bytes = fsops::read_object(Path::new(&target), sha)
                .ok_or_else(|| WsError::Internal("restored object missing".into()))?;
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent).map_err(super::io_err("create working folder"))?;
            }
            fsops::atomic_replace(&dest, &bytes).map_err(super::io_err("write working file"))?;
        }
        let ws = parse_uuid(&ws)?;
        let new_copy = new_copy
            .as_deref()
            .map(parse_uuid)
            .transpose()?
            .ok_or_else(|| WsError::Internal("operation copy".into()))?;
        fsops::write_marker(
            Path::new(&target),
            ws,
            self.profile_id,
            new_copy,
            MarkerState::Bound,
            None,
        )
        .map_err(super::io_err("rewrite target marker"))?;
        if kind == "relocate" {
            if let (Some(root), Some(copy)) = (old_root, old_copy) {
                let root = PathBuf::from(root);
                if fsops::read_marker(&root)
                    .is_some_and(|m| m.copy_id.to_string() == copy && m.workspace_id == ws)
                {
                    let _ = fsops::write_marker(
                        &root,
                        ws,
                        self.profile_id,
                        parse_uuid(&copy)?,
                        MarkerState::Retired,
                        None,
                    );
                }
            }
        }
        self.db(|c| {
            c.execute(
                "UPDATE workspace_operations SET markers_pending = 0 WHERE operation_id = ?1",
                params![id.to_string()],
            )?;
            Ok(())
        })
    }

    // ------------------------------------------------------------------ backup

    pub(crate) fn backup_destination(
        &self,
        raw: &str,
        bound: Option<&Bound>,
    ) -> Result<String, WsError> {
        let norm = fsops::classify_lexical(raw).map_err(WsError::RootInvalid)?;
        let opened = fsops::open_root(&norm).map_err(WsError::RootInvalid)?;
        if !opened.exists {
            return Err(WsError::RootInvalid(CheckReason::NotDirectory));
        }
        let root = opened.canonical;
        if fsops::is_same_or_inside(&root, &self.data_root) {
            return Err(WsError::RootInvalid(CheckReason::InsideProfile));
        }
        if fsops::is_same_or_inside(&self.data_root, &root) {
            return Err(WsError::RootInvalid(CheckReason::ContainsProfile));
        }
        let projects = self.db(|c| {
            let mut stmt =
                c.prepare("SELECT scope_root FROM fixture_projects WHERE scope_root IS NOT NULL")?;
            let r = stmt
                .query_map([], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(r)
        })?;
        if projects
            .iter()
            .any(|p| fsops::overlaps(&root, &fsops::normalize(Path::new(p))))
        {
            return Err(WsError::RootInvalid(CheckReason::OverlapsProject));
        }
        if bound.is_some_and(|b| fsops::overlaps(&root, &b.root)) {
            // A backup never writes into the workspace it copies.
            return Err(WsError::RootInvalid(CheckReason::NotEmpty));
        }
        if !fsops::probe_writable(&root) {
            return Err(WsError::RootInvalid(CheckReason::Unwritable));
        }
        Ok(root)
    }

    fn measure(&self, bound: &Bound) -> Result<(u64, u64, u64, u64), WsError> {
        let (objects, files, meta) = self.db(|c| {
            Ok((
                docs::objects_of_workspace(c, bound.workspace_id)?,
                working_files(c, bound.workspace_id)?,
                export_metadata(c, bound.workspace_id)?,
            ))
        })?;
        let meta_bytes = serde_json::to_vec(&meta)
            .map(|v| v.len() as u64)
            .unwrap_or(0);
        let root = PathBuf::from(&bound.root);
        let file_bytes: u64 = files
            .iter()
            .filter_map(|f| std::fs::metadata(rel_to_path(&root, &f.rel)).ok())
            .map(|m| m.len())
            .sum();
        let bytes = objects.iter().map(|o| o.1).sum::<u64>() + file_bytes + meta_bytes;
        Ok((
            bytes,
            meta.documents.len() as u64,
            meta.revisions.len() as u64,
            objects.len() as u64,
        ))
    }

    /// `POST /v1/workspace/backup-plans` (section 5.2).
    pub fn backup_plan(&self, req: &BackupPlanRequest) -> Result<BackupPlan, WsError> {
        let bound = self.require_ready(true)?;
        let destination = self.backup_destination(&req.destination_root, Some(&bound))?;
        let (bytes, documents, revisions, objects) = self.measure(&bound)?;
        let now = chrono::Utc::now();
        let plan = BackupPlan {
            plan_id: Uuid::new_v4(),
            workspace_id: bound.workspace_id,
            kind: bound.kind,
            destination_root: destination,
            bytes,
            documents,
            revisions,
            objects,
            requires_review: bound.kind == WorkspaceKind::External,
            created_at: now.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            expires_at: (now + chrono::Duration::seconds(PLAN_TTL_SECS))
                .to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            extra: Default::default(),
        };
        self.db(|c| {
            c.execute(
                "INSERT INTO workspace_backup_plans (plan_id, workspace_id, kind, destination_root, bytes,
                     documents, revisions, objects, created_at, expires_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    plan.plan_id.to_string(),
                    plan.workspace_id.to_string(),
                    kind_str(plan.kind),
                    plan.destination_root,
                    plan.bytes as i64,
                    plan.documents as i64,
                    plan.revisions as i64,
                    plan.objects as i64,
                    plan.created_at,
                    plan.expires_at,
                ],
            )?;
            Ok(())
        })?;
        Ok(plan)
    }

    /// `POST /v1/workspace/backups` (section 5.2).
    pub fn backup(
        self: &Arc<Self>,
        key: &str,
        req: &CreateBackup,
    ) -> Result<WorkspaceOperation, WsError> {
        let _g = self.guard()?;
        let payload = serde_json::to_value(req).map_err(|e| WsError::Internal(e.to_string()))?;
        if let Some(op) = self.replay_op("workspace_backup", key, &payload)? {
            return Ok(op);
        }
        let plan: Option<(String, String, String, i64, String)> = self.db(|c| {
            Ok(c.query_row(
                "SELECT workspace_id, kind, destination_root, bytes, expires_at FROM workspace_backup_plans
                 WHERE plan_id = ?1",
                params![req.plan_id.to_string()],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()?)
        })?;
        let Some((plan_ws, plan_kind, destination, plan_bytes, expires_at)) = plan else {
            return Err(WsError::NotFound("backup plan not found".into()));
        };
        let plan_bytes = plan_bytes as u64;
        let requires_review = parse_kind(&plan_kind)? == WorkspaceKind::External;
        if requires_review && req.reviewed_bytes != Some(plan_bytes) {
            return Err(WsError::InvalidRequest(
                "reviewed_bytes must equal the plan's bytes".into(),
            ));
        }
        let bound = self.require_ready(true)?;
        if bound.workspace_id.to_string() != plan_ws {
            return Err(WsError::InvalidRequest(
                "the plan names another workspace".into(),
            ));
        }
        // The destination may have changed since planning: check it again.
        let destination = self.backup_destination(&destination, Some(&bound))?;
        // Consistency point: detection on every working file, then one metadata read.
        self.detect_all(&bound)?;
        let (bytes, _, _, _) = self.measure(&bound)?;
        let expired = chrono::DateTime::parse_from_rfc3339(&expires_at)
            .map(|t| chrono::Utc::now() > t)
            .unwrap_or(true);
        let reviewed = req.reviewed_bytes.unwrap_or(plan_bytes);
        if expired || (requires_review && bytes > reviewed + reviewed / 10) {
            return Err(WsError::PlanStale {
                plan_id: req.plan_id,
                reviewed,
                current: bytes,
            });
        }
        let (meta, objects) = self.db(|c| {
            Ok((
                export_metadata(c, bound.workspace_id)?,
                docs::objects_of_workspace(c, bound.workspace_id)?,
            ))
        })?;
        let files = self.db(|c| working_files(c, bound.workspace_id))?;
        let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%SZ");
        let folder = PathBuf::from(&destination).join(format!(
            "apollo-workspace-{}-{stamp}",
            &bound.workspace_id.simple().to_string()[..8]
        ));
        let id = Uuid::new_v4();
        let op = self.tx(|tx| {
            insert_op(tx, id, OperationKind::Backup, bound.workspace_id, Some(&bound.root), &fsops::normalize(&folder), bound.kind, None, None, &json!({ "plan_id": req.plan_id }))?;
            tx.execute(
                "UPDATE workspace_operations SET bytes_total = ?2, objects_total = ?3 WHERE operation_id = ?1",
                params![id.to_string(), bytes as i64, (objects.len() + files.len()) as i64],
            )?;
            let op = load_op(tx, id)?.ok_or_else(|| WsError::Internal("operation missing".into()))?;
            Self::save_receipt(tx, "workspace_backup", key, &payload, &op)?;
            Ok(op)
        })?;
        let me = Arc::clone(self);
        std::thread::spawn(move || me.run_backup(id, bound, folder, meta, objects, files));
        Ok(op)
    }

    fn run_backup(
        &self,
        id: Uuid,
        bound: Bound,
        folder: PathBuf,
        meta: MetadataExport,
        objects: Vec<(String, u64)>,
        files: Vec<WorkingFile>,
    ) {
        let flag = self.cancel_flag(id);
        let src = PathBuf::from(&bound.root);
        if std::fs::create_dir(&folder).is_err() {
            return self.fail(id, OperationErrorCode::TargetUnwritable);
        }
        let meta_bytes = match serde_json::to_vec_pretty(&meta) {
            Ok(b) => b,
            Err(_) => return self.fail(id, OperationErrorCode::TargetUnwritable),
        };
        if std::fs::write(folder.join(METADATA_NAME), &meta_bytes).is_err() {
            return self.fail(id, OperationErrorCode::TargetUnwritable);
        }
        let mut bytes_done = meta_bytes.len() as u64;
        let mut done = 0;
        let mut digests = BTreeSet::new();
        for (sha, len) in &objects {
            if let Step::Cancelled = self.step(id, &flag) {
                return self.cancelled(id);
            }
            let from = fsops::object_path(&src, sha);
            if !from.is_file() {
                return self.fail(id, OperationErrorCode::ObjectMissing);
            }
            let to = folder.join("objects").join(&sha[..2]).join(sha);
            match fsops::copy_file_hashed(&from, &to) {
                Ok(d) if &d == sha => {}
                Ok(_) => return self.fail(id, OperationErrorCode::DigestMismatch),
                Err(_) => return self.fail(id, OperationErrorCode::TargetUnwritable),
            }
            digests.insert(sha.clone());
            bytes_done += len;
            done += 1;
            let _ = self.progress(id, bytes_done, done);
            if let Some(h) = &self.hook {
                h.after_copy_item(id, done);
            }
        }
        for f in &files {
            if let Step::Cancelled = self.step(id, &flag) {
                return self.cancelled(id);
            }
            let from = rel_to_path(&src, &f.rel);
            if from.is_file() {
                match fsops::copy_file_hashed(&from, &rel_to_path(&folder.join("working"), &f.rel))
                {
                    Ok(_) => {}
                    Err(_) => return self.fail(id, OperationErrorCode::TargetUnwritable),
                }
                bytes_done += std::fs::metadata(&from).map(|m| m.len()).unwrap_or(0);
            }
            done += 1;
            let _ = self.progress(id, bytes_done, done);
        }
        let _ = self.phase(id, OperationPhase::Verifying);
        for sha in &digests {
            let p = folder.join("objects").join(&sha[..2]).join(sha);
            if fsops::hash_file(&p).as_deref() != Some(sha.as_str()) {
                return self.fail(id, OperationErrorCode::DigestMismatch);
            }
        }
        if let Step::Cancelled = self.step(id, &flag) {
            return self.cancelled(id);
        }
        if let Some(h) = &self.hook {
            h.before_switch(id);
        }
        let consistency_rev = self.db(|c| Ok(Self::binding(c)?.rev)).unwrap_or(1).max(1);
        let manifest = BackupManifest {
            format: BACKUP_FORMAT.into(),
            format_version: 1,
            schema_version: apollo_core::DB_SCHEMA_VERSION,
            service_version: apollo_core::SERVICE_VERSION.into(),
            workspace_id: bound.workspace_id,
            profile_id: self.profile_id,
            source_copy_id: bound.copy_id,
            created_at: now_rfc3339(),
            consistency_binding_rev: consistency_rev,
            documents: meta.documents.len() as u64,
            revisions: meta.revisions.len() as u64,
            objects: digests.len() as u64,
            bytes: bytes_done,
            metadata_sha256: sha256_hex(&meta_bytes),
            objects_sha256: objects_digest(&digests),
        };
        // The manifest is written last; cancellation is refused from here on.
        let accepted = self.tx(|tx| {
            let cancel: i64 = tx.query_row(
                "SELECT cancel_requested FROM workspace_operations WHERE operation_id = ?1",
                params![id.to_string()],
                |r| r.get(0),
            )?;
            if cancel == 1 {
                end_op(tx, id, OperationState::Cancelled, None)?;
                return Ok(false);
            }
            tx.execute(
                "UPDATE workspace_operations SET phase = 'switching' WHERE operation_id = ?1",
                params![id.to_string()],
            )?;
            Ok(true)
        });
        if !matches!(accepted, Ok(true)) {
            return;
        }
        let bytes = match serde_json::to_vec_pretty(&manifest) {
            Ok(b) => b,
            Err(_) => return self.fail(id, OperationErrorCode::TargetUnwritable),
        };
        if fsops::atomic_replace(&folder.join(MANIFEST_NAME), &bytes).is_err() {
            return self.fail(id, OperationErrorCode::TargetUnwritable);
        }
        let _ = self.db(|c| {
            c.execute(
                "UPDATE workspace_operations SET state = 'committed', phase = 'done', finished_at = ?2, seen = 0
                 WHERE operation_id = ?1",
                params![id.to_string(), now_rfc3339()],
            )?;
            Ok(())
        });
    }

    // ------------------------------------------------------------------ restore

    /// `POST /v1/workspace/restore` (section 5.3).
    pub fn restore(
        self: &Arc<Self>,
        key: &str,
        req: &RestoreWorkspace,
    ) -> Result<WorkspaceOperation, WsError> {
        let _g = self.guard()?;
        let payload = serde_json::to_value(req).map_err(|e| WsError::Internal(e.to_string()))?;
        if let Some(op) = self.replay_op("workspace_restore", key, &payload)? {
            return Ok(op);
        }
        let (binding, running) = self.db(|c| Ok((Self::binding(c)?, Self::running_move(c)?)))?;
        if let Some((operation_id, kind)) = running {
            return Err(WsError::Busy { operation_id, kind });
        }
        if binding.rev != req.expected_binding_rev {
            return Err(WsError::BindingConflict {
                expected: req.expected_binding_rev,
                current: binding.rev,
            });
        }
        let norm = fsops::classify_lexical(&req.backup_root).map_err(WsError::RootInvalid)?;
        let opened = fsops::open_root(&norm).map_err(WsError::RootInvalid)?;
        if !opened.exists {
            return Err(WsError::RootInvalid(CheckReason::NotDirectory));
        }
        let backup = PathBuf::from(&opened.canonical);
        let manifest: BackupManifest = std::fs::read(backup.join(MANIFEST_NAME))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .ok_or(WsError::Incompatible("unknown_format"))?;
        if manifest.format != BACKUP_FORMAT || manifest.format_version != 1 {
            return Err(WsError::Incompatible("unknown_format"));
        }
        if manifest.schema_version > apollo_core::DB_SCHEMA_VERSION {
            return Err(WsError::Incompatible("newer_schema"));
        }
        if manifest.profile_id != self.profile_id {
            return Err(WsError::Foreign);
        }
        if let Some(b) = binding.bound.as_ref() {
            let ready =
                fsops::bound_root_reason(&b.root, b.workspace_id, self.profile_id, b.copy_id)
                    .is_none();
            if ready && b.workspace_id == manifest.workspace_id {
                return Err(WsError::AlreadySelected {
                    workspace_id: b.workspace_id,
                    binding_rev: binding.rev,
                });
            }
        }
        let meta_bytes = std::fs::read(backup.join(METADATA_NAME))
            .map_err(|_| WsError::Incompatible("unknown_format"))?;
        let meta_ok = sha256_hex(&meta_bytes) == manifest.metadata_sha256;
        let meta: Option<MetadataExport> = if meta_ok {
            Some(
                serde_json::from_slice(&meta_bytes)
                    .map_err(|_| WsError::Incompatible("unknown_format"))?,
            )
        } else {
            None
        };
        if let Some(m) = meta.as_ref() {
            if m.workspace_id != manifest.workspace_id {
                return Err(WsError::Incompatible("unknown_format"));
            }
            if self.db(|c| diverged(c, m))? {
                return Err(WsError::Incompatible("diverged"));
            }
        }
        let v = self
            .validate(&req.target, Purpose::EmptyTarget)
            .map_err(WsError::RootInvalid)?;
        let id = Uuid::new_v4();
        let new_copy = Uuid::new_v4();
        let target = PathBuf::from(&v.root);
        if meta.is_some() {
            fsops::create_root(&v.root)
                .map_err(|_| WsError::RootInvalid(CheckReason::Unwritable))?;
            if !fsops::acl_safe(&v.root) {
                return Err(WsError::RootInvalid(CheckReason::AclUnsafe));
            }
            fsops::write_marker(
                &target,
                manifest.workspace_id,
                self.profile_id,
                new_copy,
                MarkerState::Staging,
                Some(id),
            )
            .map_err(|_| WsError::RootInvalid(CheckReason::Unwritable))?;
            fsops::create_layout(&target)
                .map_err(|_| WsError::RootInvalid(CheckReason::Unwritable))?;
        }
        let old = binding.bound.clone();
        let op = self.tx(|tx| {
            insert_op(
                tx,
                id,
                OperationKind::Restore,
                manifest.workspace_id,
                Some(&fsops::normalize(&backup)),
                &v.root,
                v.kind,
                Some(new_copy),
                old.as_ref(),
                &json!({}),
            )?;
            if meta.is_none() {
                end_op(
                    tx,
                    id,
                    OperationState::Failed,
                    Some(OperationErrorCode::DigestMismatch),
                )?;
            }
            let op =
                load_op(tx, id)?.ok_or_else(|| WsError::Internal("operation missing".into()))?;
            Self::save_receipt(tx, "workspace_restore", key, &payload, &op)?;
            Ok(op)
        })?;
        if let Some(meta) = meta {
            let me = Arc::clone(self);
            let kind = v.kind;
            std::thread::spawn(move || {
                me.run_restore(id, backup, target, manifest, meta, new_copy, kind)
            });
        }
        Ok(op)
    }

    #[allow(clippy::too_many_arguments)]
    fn run_restore(
        &self,
        id: Uuid,
        backup: PathBuf,
        target: PathBuf,
        manifest: BackupManifest,
        meta: MetadataExport,
        new_copy: Uuid,
        kind: WorkspaceKind,
    ) {
        let flag = self.cancel_flag(id);
        let objects: BTreeMap<String, u64> = meta
            .revisions
            .iter()
            .map(|r| (r.sha256.clone(), r.byte_length))
            .collect();
        let digests: BTreeSet<String> = objects.keys().cloned().collect();
        if objects_digest(&digests) != manifest.objects_sha256 {
            return self.fail(id, OperationErrorCode::DigestMismatch);
        }
        let collections: BTreeMap<Uuid, &ExportCollection> = meta
            .collections
            .iter()
            .map(|c| (c.collection_id, c))
            .collect();
        let files: Vec<(String, String)> = meta
            .documents
            .iter()
            .filter(|d| d.state == "active")
            .filter_map(|d| {
                collections
                    .get(&d.collection_id)
                    .map(|c| (working_rel(&c.path, &d.path), d.head_sha256.clone()))
            })
            .collect();
        let _ = self.totals(
            id,
            objects.values().sum(),
            (objects.len() + files.len()) as u64,
        );
        let mut bytes_done = 0;
        let mut done = 0;
        for (sha, len) in &objects {
            if let Step::Cancelled = self.step(id, &flag) {
                return self.cancelled(id);
            }
            let from = backup.join("objects").join(&sha[..2]).join(sha);
            if !from.is_file() {
                return self.fail(id, OperationErrorCode::ObjectMissing);
            }
            match fsops::copy_file_hashed(&from, &fsops::object_path(&target, sha)) {
                Ok(d) if &d == sha => {}
                Ok(_) => return self.fail(id, OperationErrorCode::DigestMismatch),
                Err(_) => return self.fail(id, OperationErrorCode::TargetUnwritable),
            }
            bytes_done += len;
            done += 1;
            let _ = self.progress(id, bytes_done, done);
            if let Some(h) = &self.hook {
                h.after_copy_item(id, done);
            }
        }
        for (rel, _) in &files {
            if let Step::Cancelled = self.step(id, &flag) {
                return self.cancelled(id);
            }
            let from = rel_to_path(&backup.join("working"), rel);
            if from.is_file() && fsops::copy_file_hashed(&from, &rel_to_path(&target, rel)).is_err()
            {
                return self.fail(id, OperationErrorCode::TargetUnwritable);
            }
            done += 1;
            let _ = self.progress(id, bytes_done, done);
        }
        let _ = self.phase(id, OperationPhase::Verifying);
        for sha in objects.keys() {
            if !fsops::object_ok(&target, sha) {
                return self.fail(id, OperationErrorCode::DigestMismatch);
            }
        }
        if let Step::Cancelled = self.step(id, &flag) {
            return self.cancelled(id);
        }
        if let Some(h) = &self.hook {
            h.before_switch(id);
        }
        let new = Bound {
            workspace_id: manifest.workspace_id,
            copy_id: new_copy,
            kind,
            root: fsops::normalize(&target),
        };
        let available: HashSet<String> = digests.iter().cloned().collect();
        let result = self.tx(|tx| {
            let cancel: i64 = tx.query_row(
                "SELECT cancel_requested FROM workspace_operations WHERE operation_id = ?1",
                params![id.to_string()],
                |r| r.get(0),
            )?;
            if cancel == 1 {
                end_op(tx, id, OperationState::Cancelled, None)?;
                return Ok(None);
            }
            if diverged(tx, &meta)? {
                end_op(tx, id, OperationState::Failed, Some(OperationErrorCode::DigestMismatch))?;
                return Ok(None);
            }
            merge_metadata(tx, &meta)?;
            let rewrites = restore_heads(tx, manifest.workspace_id, &available, id)?;
            let rewrites =
                serde_json::to_string(&rewrites).map_err(|e| WsError::Internal(e.to_string()))?;
            let had_binding = Self::binding(tx)?.bound.is_some();
            Self::commit_binding(tx, &new, had_binding.then_some(BindingEnd::Restore))?;
            tx.execute(
                "UPDATE workspace_operations SET state = 'committed', phase = 'done', finished_at = ?2,
                     markers_pending = 1, rewrites_json = ?3, seen = 0 WHERE operation_id = ?1",
                params![id.to_string(), now_rfc3339(), rewrites],
            )?;
            Ok(Some(()))
        });
        if let Ok(Some(())) = result {
            let _ = self.finish_markers(id);
        } else if result.is_err() {
            self.fail(id, OperationErrorCode::TargetUnwritable);
        }
    }
}

/// Merges a metadata export by exact identity. Rows already present keep their store values.
fn merge_metadata(tx: &Connection, meta: &MetadataExport) -> Result<(), WsError> {
    for c in &meta.collections {
        tx.execute(
            "INSERT OR IGNORE INTO doc_collections (collection_id, workspace_id, kind, role, project_id, path, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![c.collection_id.to_string(), meta.workspace_id.to_string(), c.kind, c.role, c.project_id, c.path, c.created_at],
        )?;
    }
    for d in &meta.documents {
        tx.execute(
            "INSERT OR IGNORE INTO doc_documents (document_id, collection_id, slug, path, aliases_json, state,
                 head_revision, head_sha256, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                d.document_id.to_string(),
                d.collection_id.to_string(),
                d.slug,
                d.path,
                serde_json::to_string(&d.aliases).map_err(|e| WsError::Internal(e.to_string()))?,
                d.state,
                d.head_revision as i64,
                d.head_sha256,
                d.created_at,
                d.updated_at,
            ],
        )?;
    }
    for r in &meta.revisions {
        let added = tx.execute(
            "INSERT OR IGNORE INTO doc_revisions (document_id, revision, parent_revision, restored_from, sha256,
                 byte_length, media_type, creator_json, sections_json, evidence_json, template_json, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                r.document_id.to_string(),
                r.revision as i64,
                r.parent_revision.map(|v| v as i64),
                r.restored_from.map(|v| v as i64),
                r.sha256,
                r.byte_length as i64,
                r.media_type,
                r.creator.to_string(),
                r.sections.to_string(),
                r.evidence.to_string(),
                r.template.as_ref().map(Value::to_string),
                r.created_at,
            ],
        )?;
        if added == 1 {
            for e in meta
                .edges
                .iter()
                .filter(|e| e.document_id == r.document_id && e.revision == r.revision)
            {
                tx.execute(
                    "INSERT OR IGNORE INTO doc_edges (document_id, revision, seq, target_json, target_document_id, edge, anchor)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![
                        e.document_id.to_string(),
                        e.revision as i64,
                        e.seq,
                        e.target.to_string(),
                        e.target_document_id.map(|t| t.to_string()),
                        e.edge,
                        e.anchor,
                    ],
                )?;
            }
        }
    }
    // A store head older than the backup head moves forward to the backup head.
    for d in &meta.documents {
        tx.execute(
            "UPDATE doc_documents SET head_revision = ?2, head_sha256 = ?3, updated_at = ?4
             WHERE document_id = ?1 AND head_revision < ?2",
            params![
                d.document_id.to_string(),
                d.head_revision as i64,
                d.head_sha256,
                d.updated_at
            ],
        )?;
    }
    Ok(())
}

/// Section 5.3 step 5: a document whose recorded head has no object gets a restore-as-new
/// revision from its newest revision that has one. Returns the working files to write.
fn restore_heads(
    tx: &Connection,
    workspace_id: Uuid,
    available: &HashSet<String>,
    operation_id: Uuid,
) -> Result<Vec<(String, String)>, WsError> {
    let mut stmt = tx.prepare(
        "SELECT d.document_id, d.head_revision, d.head_sha256, c.path, d.path FROM doc_documents d
         JOIN doc_collections c ON c.collection_id = d.collection_id
         WHERE c.workspace_id = ?1 AND d.state = 'active'",
    )?;
    let docs: Vec<(String, i64, String, String, String)> = stmt
        .query_map(params![workspace_id.to_string()], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut rewrites = Vec::new();
    for (doc_id, head, head_sha, cpath, dpath) in docs {
        let rel = working_rel(&cpath, &dpath);
        if available.contains(&head_sha) {
            rewrites.push((rel, head_sha));
            continue;
        }
        let newest: Option<(i64, String, i64, String)> = {
            let mut s = tx.prepare(
                "SELECT revision, sha256, byte_length, sections_json FROM doc_revisions WHERE document_id = ?1
                 ORDER BY revision DESC",
            )?;
            let rows = s
                .query_map(params![doc_id], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                })?
                .collect::<rusqlite::Result<Vec<(i64, String, i64, String)>>>()?;
            rows.into_iter().find(|r| available.contains(&r.1))
        };
        let Some((from_rev, sha, len, sections)) = newest else {
            continue;
        };
        let revision = head + 1;
        let creator = Creator::BackupRestore { operation_id };
        tx.execute(
            "INSERT INTO doc_revisions (document_id, revision, parent_revision, restored_from, sha256,
                 byte_length, media_type, creator_json, sections_json, evidence_json, template_json, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, '[]', NULL, ?10)",
            params![
                doc_id,
                revision,
                head,
                from_rev,
                sha,
                len,
                MEDIA_TYPE,
                serde_json::to_string(&creator).map_err(|e| WsError::Internal(e.to_string()))?,
                sections,
                now_rfc3339(),
            ],
        )?;
        tx.execute(
            "INSERT INTO doc_edges (document_id, revision, seq, target_json, target_document_id, edge, anchor)
             SELECT document_id, ?2, seq, target_json, target_document_id, edge, anchor FROM doc_edges
             WHERE document_id = ?1 AND revision = ?3",
            params![doc_id, revision, from_rev],
        )?;
        tx.execute(
            "UPDATE doc_documents SET head_revision = ?2, head_sha256 = ?3, updated_at = ?4 WHERE document_id = ?1",
            params![doc_id, revision, sha, now_rfc3339()],
        )?;
        rewrites.push((rel, sha));
    }
    Ok(rewrites)
}

/// Start-up recovery (section 4.5): unfinished operations end `abandoned`, committed operations
/// complete their marker rewrites.
pub(crate) fn recover(ws: &Workspaces) -> Result<(), WsError> {
    ws.db(|c| {
        c.execute(
            "UPDATE workspace_operations SET state = 'abandoned', finished_at = ?1, seen = 0
             WHERE state = 'running'",
            params![now_rfc3339()],
        )?;
        Ok(())
    })?;
    let pending: Vec<Uuid> = ws.db(|c| {
        let mut stmt =
            c.prepare("SELECT operation_id FROM workspace_operations WHERE markers_pending = 1")?;
        let r = stmt
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        r.iter().map(|s| parse_uuid(s)).collect()
    })?;
    for id in pending {
        ws.finish_markers(id)?;
    }
    Ok(())
}
