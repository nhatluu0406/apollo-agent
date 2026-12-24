//! R1.0a profile backup (service) and offline restore (CLI), `contracts/v1/profile-backup.md`.
//!
//! Backup runs inside the runner. Its consistency point holds the workspace lock and the store
//! connection, so no admission, run transition or document write commits while the snapshot is
//! taken. Restore runs without a service, into a fresh destination guarded by the owner lock,
//! verifies every byte before it writes and publishes `profile.json` last.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use apollo_core::backup::{
    BackupOpError, BackupOpErrorCode, BackupOpPhase, BackupOpState, BusyReason,
    CreateProfileBackup, ExcludedCategory, ManifestFile, ManifestWorkspace, ProfileBackupManifest,
    ProfileBackupOperation, ProfileBackupPlan, ProfileBackupPlanRequest, ProfileRestoreReport,
    RestorePolicy, RestoreRefusal, RestoreWorkspaceResult, RestoredWorkspaceState, SchedulesState,
    WorkspacePart, WorkspacePartState, DIAGNOSTICS_PREF_NAME, EXCLUDED, MANIFEST_FORMAT,
    MANIFEST_NAME, PLAN_TTL_SECS, STORE_NAME,
};
use apollo_core::documents::{MarkerState, WorkspaceKind};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::store::StateStore;
use crate::workspace::fsops::{is_reparse_refusal, open_regular};
use crate::workspace::ops::{rel_to_path, working_files};
use crate::workspace::{docs, fsops, Bound, Workspaces, WsError};

/// Largest manifest restore reads (a profile with many evidence files stays far below this).
const MAX_MANIFEST_BYTES: usize = 64 * 1024 * 1024;
/// The profile folders whose regular files are copied as they are (contract section 2).
const BLOB_DIRS: [&str; 2] = ["evidence", "artifacts"];

// ---------------------------------------------------------------------------------- errors

#[derive(Debug)]
pub enum BackupError {
    Busy(BusyReason),
    PlanStale {
        plan_id: Uuid,
        reviewed: u64,
        current: u64,
    },
    Workspace(WsError),
    NotFound(String),
    InvalidRequest(String),
    IdempotencyConflict,
    Internal(String),
}

impl From<WsError> for BackupError {
    fn from(e: WsError) -> Self {
        Self::Workspace(e)
    }
}

impl BackupError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Busy(_) => "backup_busy",
            Self::PlanStale { .. } => "backup_plan_stale",
            Self::Workspace(e) => e.code(),
            Self::NotFound(_) => "not_found",
            Self::InvalidRequest(_) => "invalid_request",
            Self::IdempotencyConflict => "idempotency_conflict",
            Self::Internal(_) => "internal_error",
        }
    }

    pub fn http_status(&self) -> u16 {
        match self {
            Self::Busy(_) | Self::PlanStale { .. } | Self::IdempotencyConflict => 409,
            Self::Workspace(e) => e.http_status(),
            Self::NotFound(_) => 404,
            Self::InvalidRequest(_) => 400,
            Self::Internal(_) => 500,
        }
    }

    pub fn message(&self) -> String {
        match self {
            Self::Busy(r) => format!("a profile backup cannot start now ({})", busy_str(*r)),
            Self::PlanStale { .. } => "the backup plan is stale; plan again".into(),
            Self::Workspace(e) => e.message(),
            Self::NotFound(m) | Self::InvalidRequest(m) | Self::Internal(m) => m.clone(),
            Self::IdempotencyConflict => {
                "the idempotency key was used with a different request".into()
            }
        }
    }

    pub fn details(&self) -> Value {
        match self {
            Self::Busy(r) => json!({ "reason": busy_str(*r) }),
            Self::PlanStale {
                plan_id,
                reviewed,
                current,
            } => {
                json!({ "plan_id": plan_id, "reviewed_bytes": reviewed, "current_bytes": current })
            }
            Self::Workspace(e) => e.details(),
            _ => json!({}),
        }
    }
}

fn busy_str(r: BusyReason) -> &'static str {
    match r {
        BusyReason::ActiveRuns => "active_runs",
        BusyReason::WorkspaceOperation => "workspace_operation",
        BusyReason::BackupRunning => "backup_running",
    }
}

fn internal(context: &str) -> impl Fn(rusqlite::Error) -> BackupError + '_ {
    move |e| BackupError::Internal(format!("{context}: {e}"))
}

/// Test seam: called after each copied file of a backup or a restore.
pub trait BackupHook: Send + Sync {
    /// Returning an error makes the restore fail at that point (mid-operation failure).
    fn after_restore_file(&self, _done: u64) -> std::io::Result<()> {
        Ok(())
    }
    fn after_backup_file(&self, _operation_id: Uuid, _done: u64) {}
}

// ---------------------------------------------------------------------------------- backup

struct PlanRecord {
    plan: ProfileBackupPlan,
}

struct Receipt {
    payload: Value,
    operation_id: Uuid,
}

/// One file the backup copies: its source, the root it must stay inside and its path below
/// that root, its path in the backup and, for an object, the digest its bytes must have.
#[derive(Debug, Clone)]
struct Item {
    source: PathBuf,
    base: PathBuf,
    inner: String,
    rel: String,
    expect: Option<String>,
}

impl Item {
    fn new(base: &Path, inner: String, rel: String, expect: Option<String>) -> Self {
        Item {
            source: rel_to_path(base, &inner),
            base: base.to_path_buf(),
            inner,
            rel,
            expect,
        }
    }

    /// No folder between the root and the file is a reparse point.
    fn parents_plain(&self) -> bool {
        let parts: Vec<&str> = self.inner.split('/').collect();
        fsops::no_reparse_below(&self.base, &parts[..parts.len().saturating_sub(1)])
    }
}

pub struct ProfileBackups {
    store: StateStore,
    workspaces: Arc<Workspaces>,
    data_root: PathBuf,
    plans: Mutex<HashMap<Uuid, PlanRecord>>,
    operations: Mutex<HashMap<Uuid, ProfileBackupOperation>>,
    receipts: Mutex<HashMap<String, Receipt>>,
    running: AtomicBool,
    hook: Option<Arc<dyn BackupHook>>,
}

/// Contract section 3.2 step 1: the first reason a backup cannot start, from the store.
fn busy_reason(conn: &Connection) -> Result<Option<BusyReason>, BackupError> {
    let running_ops: i64 = if table_exists(conn, "workspace_operations")? {
        conn.query_row(
            "SELECT COUNT(*) FROM workspace_operations WHERE state = 'running'",
            [],
            |r| r.get(0),
        )
        .map_err(internal("count workspace operations"))?
    } else {
        0
    };
    if running_ops > 0 {
        return Ok(Some(BusyReason::WorkspaceOperation));
    }
    let active: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM runs
             WHERE state IN ('queued', 'running', 'waiting_for_input', 'verifying')",
            [],
            |r| r.get(0),
        )
        .map_err(internal("count active runs"))?;
    Ok((active > 0).then_some(BusyReason::ActiveRuns))
}

fn table_exists(conn: &Connection, name: &str) -> Result<bool, BackupError> {
    conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
        params![name],
        |r| r.get::<_, i64>(0),
    )
    .map(|n| n > 0)
    .map_err(internal("read schema"))
}

fn now_rfc3339() -> String {
    fsops::now_rfc3339()
}

/// Lists the regular files beneath `base/<dir>` as `<dir>/a/b` paths. A reparse point is
/// skipped: the profile never creates one, and a backup never follows one.
fn list_blobs(base: &Path, dir: &str) -> Vec<(PathBuf, String, u64)> {
    let mut out = Vec::new();
    if !fsops::no_reparse_below(base, &[dir]) {
        return out;
    }
    let mut stack = vec![(base.join(dir), dir.to_string())];
    while let Some((path, rel)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&path) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(meta) = std::fs::symlink_metadata(entry.path()) else {
                continue;
            };
            if is_reparse(&meta) {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let child = format!("{rel}/{name}");
            if meta.is_dir() {
                stack.push((entry.path(), child));
            } else if meta.is_file() {
                out.push((entry.path(), child, meta.len()));
            }
        }
    }
    out.sort_by(|a, b| a.1.cmp(&b.1));
    out
}

fn is_reparse(meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    meta.file_type().is_symlink()
}

impl ProfileBackups {
    pub fn new(
        store: StateStore,
        workspaces: Arc<Workspaces>,
        data_root: &Path,
        hook: Option<Arc<dyn BackupHook>>,
    ) -> Self {
        Self {
            store,
            workspaces,
            data_root: data_root.to_path_buf(),
            plans: Mutex::new(HashMap::new()),
            operations: Mutex::new(HashMap::new()),
            receipts: Mutex::new(HashMap::new()),
            running: AtomicBool::new(false),
            hook,
        }
    }

    fn db<T>(
        &self,
        f: impl FnOnce(&Connection) -> Result<T, BackupError>,
    ) -> Result<T, BackupError> {
        if self.store.is_closed() {
            return Err(WsError::ServiceDraining.into());
        }
        let mut out = None;
        self.store
            .with_connection(|c| {
                out = Some(f(c));
                Ok(())
            })
            .map_err(|_| BackupError::Workspace(WsError::ServiceDraining))?;
        out.unwrap_or(Err(BackupError::Workspace(WsError::ServiceDraining)))
    }

    /// The bound workspace and whether this backup includes it (contract section 3.1).
    fn workspace_choice(
        &self,
        include_workspace: bool,
    ) -> Result<(Option<Bound>, WorkspacePartState), BackupError> {
        let binding = self.db(|c| Ok(Workspaces::binding(c)?))?;
        Ok(match binding.bound {
            None => (None, WorkspacePartState::Unselected),
            Some(b) => {
                let included = b.kind == WorkspaceKind::PortableDefault || include_workspace;
                let state = if included {
                    WorkspacePartState::Included
                } else {
                    WorkspacePartState::NotIncluded
                };
                (Some(b), state)
            }
        })
    }

    /// The profile part: store size and every evidence, artifact and preference file.
    fn profile_items(&self) -> Result<(Vec<Item>, u64), BackupError> {
        let mut items = Vec::new();
        let mut bytes = self.db(|c| {
            c.query_row(
                "SELECT page_count * page_size FROM pragma_page_count(), pragma_page_size()",
                [],
                |r| r.get::<_, i64>(0),
            )
            .map(|n| n.max(0) as u64)
            .map_err(internal("measure store"))
        })?;
        let pref = self.data_root.join(DIAGNOSTICS_PREF_NAME);
        if let Ok(meta) = std::fs::symlink_metadata(&pref) {
            if meta.is_file() && !is_reparse(&meta) {
                bytes += meta.len();
                items.push(Item::new(
                    &self.data_root,
                    DIAGNOSTICS_PREF_NAME.into(),
                    DIAGNOSTICS_PREF_NAME.into(),
                    None,
                ));
            }
        }
        for dir in BLOB_DIRS {
            for (_, rel, len) in list_blobs(&self.data_root, dir) {
                bytes += len;
                items.push(Item::new(&self.data_root, rel.clone(), rel, None));
            }
        }
        Ok((items, bytes))
    }

    /// The workspace part: every object the store names and every live working file.
    fn workspace_items(
        &self,
        conn: &Connection,
        bound: &Bound,
    ) -> Result<(Vec<Item>, u64, u64), BackupError> {
        let root = PathBuf::from(&bound.root);
        let objects = docs::objects_of_workspace(conn, bound.workspace_id)?;
        let files = working_files(conn, bound.workspace_id)?;
        let mut items = Vec::new();
        let mut bytes = 0;
        for (sha, len) in &objects {
            bytes += len;
            items.push(Item::new(
                &root,
                fsops::object_rel(sha),
                format!("workspace/objects/{}/{sha}", &sha[..2]),
                Some(sha.clone()),
            ));
        }
        let object_count = objects.len() as u64;
        for f in files {
            let item = Item::new(
                &root,
                f.rel.clone(),
                format!("workspace/working/{}", f.rel),
                None,
            );
            if let Ok(meta) = std::fs::symlink_metadata(&item.source) {
                if meta.is_file() && !is_reparse(&meta) {
                    bytes += meta.len();
                }
            }
            items.push(item);
        }
        Ok((items, bytes, object_count))
    }

    /// `POST /v1/profile/backup-plans` (contract section 3.1).
    pub fn plan(&self, req: &ProfileBackupPlanRequest) -> Result<ProfileBackupPlan, BackupError> {
        let (bound, state) = self.workspace_choice(req.include_workspace)?;
        let destination = self
            .workspaces
            .backup_destination(&req.destination_root, bound.as_ref())?;
        let (profile_items, profile_bytes) = self.profile_items()?;
        let (ws_bytes, objects, files) = match (&bound, state) {
            (Some(b), WorkspacePartState::Included) => {
                self.workspaces.require_ready(false)?;
                let (items, bytes, objects) = self.db(|c| self.workspace_items(c, b))?;
                (bytes, objects, items.len() as u64 - objects)
            }
            _ => (0, 0, 0),
        };
        let now = chrono::Utc::now();
        let requires_review = state == WorkspacePartState::Included
            && bound.as_ref().map(|b| b.kind) == Some(WorkspaceKind::External);
        let plan = ProfileBackupPlan {
            plan_id: Uuid::new_v4(),
            profile_id: self.store.profile_id(),
            destination_root: destination,
            profile_bytes,
            profile_files: profile_items.len() as u64 + 1,
            workspace: WorkspacePart {
                state,
                kind: bound.as_ref().map(|b| b.kind),
                workspace_id: bound.as_ref().map(|b| b.workspace_id),
                bytes: ws_bytes,
                objects,
                files,
            },
            bytes: profile_bytes + ws_bytes,
            requires_review,
            excluded: EXCLUDED.to_vec(),
            created_at: now.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            expires_at: (now + chrono::Duration::seconds(PLAN_TTL_SECS))
                .to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        };
        let mut plans = self.plans.lock().map_err(|_| poisoned())?;
        plans.retain(|_, p| !expired(&p.plan.expires_at));
        plans.insert(plan.plan_id, PlanRecord { plan: plan.clone() });
        Ok(plan)
    }

    /// `GET /v1/profile/backups/{operation_id}`.
    pub fn operation(&self, id: Uuid) -> Result<ProfileBackupOperation, BackupError> {
        self.operations
            .lock()
            .map_err(|_| poisoned())?
            .get(&id)
            .cloned()
            .ok_or_else(|| BackupError::NotFound("backup operation not found".into()))
    }

    /// `POST /v1/profile/backups` (contract section 3.2).
    pub fn create(
        self: &Arc<Self>,
        key: &str,
        req: &CreateProfileBackup,
    ) -> Result<ProfileBackupOperation, BackupError> {
        let payload =
            serde_json::to_value(req).map_err(|e| BackupError::Internal(e.to_string()))?;
        if let Some(r) = self.receipts.lock().map_err(|_| poisoned())?.get(key) {
            if r.payload != payload {
                return Err(BackupError::IdempotencyConflict);
            }
            return self.operation(r.operation_id);
        }
        let plan = self
            .plans
            .lock()
            .map_err(|_| poisoned())?
            .get(&req.plan_id)
            .map(|p| p.plan.clone())
            .ok_or_else(|| BackupError::NotFound("backup plan not found".into()))?;
        if plan.requires_review && req.reviewed_bytes != Some(plan.bytes) {
            return Err(BackupError::InvalidRequest(
                "reviewed_bytes must equal the plan's bytes".into(),
            ));
        }
        if self
            .running
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Err(BackupError::Busy(BusyReason::BackupRunning));
        }
        match self.start(key, req, &plan, payload) {
            Ok(op) => Ok(op),
            Err(e) => {
                self.running.store(false, Ordering::SeqCst);
                Err(e)
            }
        }
    }

    fn start(
        self: &Arc<Self>,
        key: &str,
        req: &CreateProfileBackup,
        plan: &ProfileBackupPlan,
        payload: Value,
    ) -> Result<ProfileBackupOperation, BackupError> {
        let include = plan.workspace.state == WorkspacePartState::Included;
        let (bound, state) = self.workspace_choice(include)?;
        if bound.as_ref().map(|b| b.workspace_id) != plan.workspace.workspace_id
            || state != plan.workspace.state
        {
            return Err(BackupError::PlanStale {
                plan_id: plan.plan_id,
                reviewed: req.reviewed_bytes.unwrap_or(plan.bytes),
                current: 0,
            });
        }
        // Cheap refusals before the locks, so a busy profile or an expired plan never sees a
        // new folder. The plan is checked again after the snapshot.
        if let Some(reason) = self.db(busy_reason)? {
            return Err(BackupError::Busy(reason));
        }
        if expired(&plan.expires_at) {
            return Err(BackupError::PlanStale {
                plan_id: plan.plan_id,
                reviewed: req.reviewed_bytes.unwrap_or(plan.bytes),
                current: plan.bytes,
            });
        }
        let destination = self
            .workspaces
            .backup_destination(&plan.destination_root, bound.as_ref())?;
        let profile_id = self.store.profile_id();
        let name = format!(
            "apollo-profile-{}-{}",
            &profile_id.simple().to_string()[..8],
            chrono::Utc::now().format("%Y%m%dT%H%M%SZ")
        );
        let folder = PathBuf::from(&destination).join(&name);

        // Consistency point (contract section 3.2 step 2).
        let ws_guard = self.workspaces.guard()?;
        if let (Some(b), WorkspacePartState::Included) = (&bound, state) {
            self.workspaces.require_ready(true)?;
            self.workspaces.detect_all(b)?;
        }
        std::fs::create_dir(&folder).map_err(|_| {
            BackupError::Workspace(WsError::RootInvalid(
                apollo_core::documents::CheckReason::NotEmpty,
            ))
        })?;
        let snapshot = folder.join(STORE_NAME);
        let snap = self.db(|c| {
            if let Some(reason) = busy_reason(c)? {
                return Err(BackupError::Busy(reason));
            }
            c.execute("VACUUM INTO ?1", params![snapshot.to_string_lossy()])
                .map_err(internal("snapshot store"))?;
            let ws = match (&bound, state) {
                (Some(b), WorkspacePartState::Included) => Some(self.workspace_items(c, b)?),
                _ => None,
            };
            Ok(ws)
        });
        let ws_part = match snap {
            Ok(ws) => ws,
            Err(e) => {
                let _ = std::fs::remove_file(&snapshot);
                let _ = std::fs::remove_dir(&folder);
                return Err(e);
            }
        };
        let (mut items, _) = self.profile_items()?;
        drop(ws_guard);

        let snapshot_len = std::fs::metadata(&snapshot).map(|m| m.len()).unwrap_or(0);
        let mut total: u64 = snapshot_len
            + items
                .iter()
                .filter_map(|i| std::fs::symlink_metadata(&i.source).ok())
                .map(|m| m.len())
                .sum::<u64>();
        if let Some((ws_items, ws_bytes, _)) = ws_part {
            total += ws_bytes;
            items.extend(ws_items);
        }
        let reviewed = req.reviewed_bytes.unwrap_or(plan.bytes);
        if expired(&plan.expires_at) || (plan.requires_review && total > reviewed + reviewed / 10) {
            let _ = std::fs::remove_file(&snapshot);
            let _ = std::fs::remove_dir(&folder);
            return Err(BackupError::PlanStale {
                plan_id: plan.plan_id,
                reviewed,
                current: total,
            });
        }

        let manifest_ws = ManifestWorkspace {
            state,
            kind: bound.as_ref().map(|b| b.kind),
            workspace_id: bound.as_ref().map(|b| b.workspace_id),
            copy_id: bound.as_ref().map(|b| b.copy_id),
        };
        let id = Uuid::new_v4();
        let op = ProfileBackupOperation {
            operation_id: id,
            plan_id: plan.plan_id,
            state: BackupOpState::Running,
            phase: BackupOpPhase::Copying,
            bytes_done: snapshot_len,
            bytes_total: total,
            files_done: 1,
            files_total: items.len() as u64 + 1,
            backup_name: Some(name),
            error: None,
            started_at: now_rfc3339(),
            finished_at: None,
        };
        self.operations
            .lock()
            .map_err(|_| poisoned())?
            .insert(id, op.clone());
        self.receipts.lock().map_err(|_| poisoned())?.insert(
            key.to_string(),
            Receipt {
                payload,
                operation_id: id,
            },
        );
        let me = Arc::clone(self);
        std::thread::spawn(move || {
            let result = me.copy(id, &folder, &snapshot, &items, manifest_ws);
            me.finish(id, result);
        });
        Ok(op)
    }

    fn update(&self, id: Uuid, f: impl FnOnce(&mut ProfileBackupOperation)) {
        if let Ok(mut ops) = self.operations.lock() {
            if let Some(op) = ops.get_mut(&id) {
                f(op);
            }
        }
    }

    fn copy(
        &self,
        id: Uuid,
        folder: &Path,
        snapshot: &Path,
        items: &[Item],
        workspace: ManifestWorkspace,
    ) -> Result<(), BackupOpErrorCode> {
        let mut files = Vec::with_capacity(items.len() + 1);
        let (sha, len) = hash_with_len(snapshot).ok_or(BackupOpErrorCode::TargetUnwritable)?;
        files.push(ManifestFile {
            path: STORE_NAME.into(),
            bytes: len,
            sha256: sha,
        });
        let mut done = 1;
        for item in items {
            let to = folder.join(item.rel.replace('/', "\\"));
            if !item.parents_plain() {
                return Err(BackupOpErrorCode::ReparsePoint);
            }
            let (sha, len) = match copy_hashed(&item.source, &to, false) {
                Ok(v) => v,
                Err(e) if is_reparse_refusal(&e) => return Err(BackupOpErrorCode::ReparsePoint),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    return Err(BackupOpErrorCode::FileMissing)
                }
                Err(_) => return Err(BackupOpErrorCode::TargetUnwritable),
            };
            if item.expect.as_deref().is_some_and(|e| e != sha) {
                return Err(BackupOpErrorCode::DigestMismatch);
            }
            done += 1;
            self.update(id, |op| {
                op.bytes_done += len;
                op.files_done = done;
            });
            files.push(ManifestFile {
                path: item.rel.clone(),
                bytes: len,
                sha256: sha,
            });
            if let Some(h) = &self.hook {
                h.after_backup_file(id, done);
            }
        }
        self.update(id, |op| op.phase = BackupOpPhase::Verifying);
        for f in &files {
            let p = folder.join(f.path.replace('/', "\\"));
            if hash_with_len(&p).map(|(s, _)| s) != Some(f.sha256.clone()) {
                return Err(BackupOpErrorCode::DigestMismatch);
            }
        }
        let manifest = ProfileBackupManifest {
            format: MANIFEST_FORMAT.into(),
            format_version: 1,
            backup_id: id,
            profile_id: self.store.profile_id(),
            schema_version: apollo_core::DB_SCHEMA_VERSION,
            service_version: apollo_core::SERVICE_VERSION.into(),
            created_at: now_rfc3339(),
            workspace,
            files,
            excluded: EXCLUDED.to_vec(),
            restore: RestorePolicy {
                schedules: SchedulesState::Paused,
            },
        };
        manifest
            .check()
            .map_err(|_| BackupOpErrorCode::TargetUnwritable)?;
        let bytes = serde_json::to_vec_pretty(&manifest)
            .map_err(|_| BackupOpErrorCode::TargetUnwritable)?;
        fsops::atomic_replace(&folder.join(MANIFEST_NAME), &bytes)
            .map_err(|_| BackupOpErrorCode::TargetUnwritable)
    }

    fn finish(&self, id: Uuid, result: Result<(), BackupOpErrorCode>) {
        self.update(id, |op| {
            op.finished_at = Some(now_rfc3339());
            match result {
                Ok(()) => {
                    op.state = BackupOpState::Committed;
                    op.phase = BackupOpPhase::Done;
                    op.bytes_done = op.bytes_total;
                    op.files_done = op.files_total;
                }
                Err(code) => {
                    op.state = BackupOpState::Failed;
                    op.error = Some(BackupOpError { code });
                }
            }
        });
        self.running.store(false, Ordering::SeqCst);
    }
}

fn poisoned() -> BackupError {
    BackupError::Internal("backup state poisoned".into())
}

fn expired(expires_at: &str) -> bool {
    chrono::DateTime::parse_from_rfc3339(expires_at)
        .map(|t| chrono::Utc::now() > t)
        .unwrap_or(true)
}

fn hash_with_len(path: &Path) -> Option<(String, u64)> {
    let mut file = std::fs::File::open(path).ok()?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut len = 0u64;
    loop {
        let n = file.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        len += n as u64;
        hasher.update(&buf[..n]);
    }
    Some((hex(&hasher.finalize()), len))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Copies `from` to `to` (creating parents), hashing what it reads. With `create_new` the
/// target must not exist, so restore never overwrites a file.
fn copy_hashed(from: &Path, to: &Path, create_new: bool) -> std::io::Result<(String, u64)> {
    let mut src = open_regular(from)?;
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true);
    if create_new {
        opts.create_new(true);
    } else {
        opts.create(true).truncate(true);
    }
    let mut dst = opts.open(to)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut len = 0u64;
    loop {
        let n = src.read(&mut buf)?;
        if n == 0 {
            break;
        }
        len += n as u64;
        hasher.update(&buf[..n]);
        dst.write_all(&buf[..n])?;
    }
    dst.sync_all()?;
    Ok((hex(&hasher.finalize()), len))
}

// ---------------------------------------------------------------------------------- restore

#[derive(Debug)]
pub struct RestoreError {
    pub reason: RestoreRefusal,
    pub message: String,
}

impl RestoreError {
    fn new(reason: RestoreRefusal, message: impl Into<String>) -> Self {
        Self {
            reason,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for RestoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.reason.as_str(), self.message)
    }
}

impl std::error::Error for RestoreError {}

pub struct RestoreRequest<'a> {
    pub backup: &'a Path,
    pub data_dir: &'a Path,
    pub workspace_root: Option<&'a Path>,
}

/// What restore created, in creation order, so a failure removes exactly these.
#[derive(Default)]
struct Created {
    paths: Vec<(PathBuf, bool)>,
}

impl Created {
    fn dir(&mut self, path: &Path) -> std::io::Result<()> {
        if std::fs::symlink_metadata(path).is_ok() {
            return Ok(());
        }
        if let Some(parent) = path.parent() {
            if std::fs::symlink_metadata(parent).is_err() {
                self.dir(parent)?;
            }
        }
        std::fs::create_dir(path)?;
        self.paths.push((path.to_path_buf(), true));
        Ok(())
    }

    fn protected_dir(&mut self, path: &Path) -> std::io::Result<()> {
        if std::fs::symlink_metadata(path).is_ok() {
            return Ok(());
        }
        fsops::create_root(&fsops::normalize(path))?;
        self.paths.push((path.to_path_buf(), true));
        Ok(())
    }

    fn file(&mut self, path: &Path) {
        self.paths.push((path.to_path_buf(), false));
    }

    fn undo(&mut self) {
        for (path, is_dir) in self.paths.drain(..).rev() {
            if is_dir {
                let _ = std::fs::remove_dir(&path);
            } else {
                let _ = std::fs::remove_file(&path);
            }
        }
    }
}

fn refuse(reason: RestoreRefusal, message: &str) -> RestoreError {
    RestoreError::new(reason, message)
}

/// Contract section 6 step 1 for one target: a canonical, absent or empty local folder.
fn fresh_target(raw: &Path, reason: RestoreRefusal) -> Result<String, RestoreError> {
    let norm = fsops::classify_lexical(&raw.to_string_lossy())
        .map_err(|_| refuse(reason, "not an absolute local folder"))?;
    let opened = fsops::open_root(&norm).map_err(|r| {
        let reparse = matches!(r, apollo_core::documents::CheckReason::ReparsePoint);
        refuse(
            if reparse {
                RestoreRefusal::ReparsePoint
            } else {
                reason
            },
            "the folder cannot be used",
        )
    })?;
    if opened.exists {
        let mut entries = std::fs::read_dir(&opened.canonical)
            .map_err(|_| refuse(reason, "the folder cannot be read"))?;
        if entries.next().is_some() {
            return Err(refuse(
                if reason == RestoreRefusal::DestinationInvalid {
                    RestoreRefusal::DestinationNotEmpty
                } else {
                    RestoreRefusal::WorkspaceRootInvalid
                },
                "the folder is not empty",
            ));
        }
    }
    Ok(opened.canonical)
}

/// Lists every file and folder in the backup, refusing reparse points (contract 6 step 3).
fn walk_backup(root: &Path) -> Result<BTreeMap<String, u64>, RestoreError> {
    let mut out = BTreeMap::new();
    let mut stack = vec![(root.to_path_buf(), String::new())];
    while let Some((dir, rel)) = stack.pop() {
        let entries = std::fs::read_dir(&dir)
            .map_err(|_| refuse(RestoreRefusal::MissingFile, "backup folder unreadable"))?;
        for entry in entries {
            let entry =
                entry.map_err(|_| refuse(RestoreRefusal::MissingFile, "backup unreadable"))?;
            let meta = std::fs::symlink_metadata(entry.path())
                .map_err(|_| refuse(RestoreRefusal::MissingFile, "backup unreadable"))?;
            if is_reparse(&meta) {
                return Err(refuse(
                    RestoreRefusal::ReparsePoint,
                    "the backup holds a reparse point",
                ));
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let child = if rel.is_empty() {
                name
            } else {
                format!("{rel}/{name}")
            };
            if meta.is_dir() {
                stack.push((entry.path(), child));
            } else {
                out.insert(child, meta.len());
            }
        }
    }
    Ok(out)
}

fn read_manifest(backup: &Path) -> Result<ProfileBackupManifest, RestoreError> {
    let path = backup.join(MANIFEST_NAME);
    let meta = std::fs::symlink_metadata(&path)
        .map_err(|_| refuse(RestoreRefusal::MalformedManifest, "no manifest"))?;
    if is_reparse(&meta) {
        return Err(refuse(
            RestoreRefusal::ReparsePoint,
            "manifest is a reparse point",
        ));
    }
    if !meta.is_file() || meta.len() as usize > MAX_MANIFEST_BYTES {
        return Err(refuse(
            RestoreRefusal::MalformedManifest,
            "manifest unreadable",
        ));
    }
    let bytes = std::fs::read(&path)
        .map_err(|_| refuse(RestoreRefusal::MalformedManifest, "manifest unreadable"))?;
    let value: Value =
        apollo_core::admission::parse_strict_request_within(&bytes, MAX_MANIFEST_BYTES, "manifest")
            .map_err(|_| {
                refuse(
                    RestoreRefusal::MalformedManifest,
                    "manifest is not strict JSON",
                )
            })?;
    if value.get("format").and_then(Value::as_str) != Some(MANIFEST_FORMAT)
        || value.get("format_version").and_then(Value::as_u64) != Some(1)
    {
        return Err(refuse(
            RestoreRefusal::UnknownFormat,
            "unknown backup format",
        ));
    }
    if value
        .get("schema_version")
        .and_then(Value::as_i64)
        .is_some_and(|v| v > apollo_core::DB_SCHEMA_VERSION)
    {
        return Err(refuse(
            RestoreRefusal::NewerSchema,
            "the backup is newer than this Apollo",
        ));
    }
    let manifest: ProfileBackupManifest = serde_json::from_value(value)
        .map_err(|_| refuse(RestoreRefusal::MalformedManifest, "manifest fields"))?;
    manifest
        .check()
        .map_err(|_| refuse(RestoreRefusal::MalformedPath, "manifest path rule"))?;
    Ok(manifest)
}

/// Checks the snapshot in place, read-only (contract 6 step 4).
fn check_snapshot(path: &Path, manifest: &ProfileBackupManifest) -> Result<(), RestoreError> {
    let integrity = |m: &str| refuse(RestoreRefusal::IntegrityFailed, m);
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|_| integrity("snapshot unreadable"))?;
    let ok: String = conn
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .map_err(|_| integrity("integrity check failed"))?;
    if ok != "ok" {
        return Err(integrity("integrity check failed"));
    }
    let meta = |key: &str| -> Option<String> {
        conn.query_row("SELECT value FROM meta WHERE key = ?1", params![key], |r| {
            r.get(0)
        })
        .optional()
        .ok()
        .flatten()
    };
    if meta("profile_id").as_deref() != Some(manifest.profile_id.to_string().as_str()) {
        return Err(integrity("snapshot names another profile"));
    }
    let schema: i64 = meta("db_schema_version")
        .and_then(|v| v.parse().ok())
        .ok_or_else(|| integrity("snapshot schema unknown"))?;
    if schema > apollo_core::DB_SCHEMA_VERSION {
        return Err(refuse(
            RestoreRefusal::NewerSchema,
            "the backup is newer than this Apollo",
        ));
    }
    if schema != manifest.schema_version {
        return Err(integrity("snapshot schema differs from the manifest"));
    }
    let pair = |m: &str| refuse(RestoreRefusal::MismatchedPair, m);
    let has_binding = table_exists(&conn, "workspace_binding").unwrap_or(false);
    let binding: Option<(Option<String>, Option<String>, Option<String>)> = if has_binding {
        conn.query_row(
            "SELECT workspace_id, copy_id, kind FROM workspace_binding WHERE singleton = 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(|_| integrity("binding unreadable"))?
    } else {
        None
    };
    let ws = &manifest.workspace;
    let bound_ws = binding.as_ref().and_then(|b| b.0.clone());
    let bound_copy = binding.as_ref().and_then(|b| b.1.clone());
    let bound_kind = binding.as_ref().and_then(|b| b.2.clone());
    if bound_ws != ws.workspace_id.map(|u| u.to_string())
        || bound_copy != ws.copy_id.map(|u| u.to_string())
        || bound_kind.as_deref() != ws.kind.map(crate::workspace::kind_str)
    {
        return Err(pair(
            "the workspace part does not match the profile binding",
        ));
    }
    match (ws.state, ws.workspace_id) {
        (WorkspacePartState::Unselected, None) => {}
        (WorkspacePartState::Unselected, Some(_)) | (_, None) => {
            return Err(pair("workspace part state"))
        }
        (WorkspacePartState::NotIncluded, Some(_)) => {}
        (WorkspacePartState::Included, Some(ws_id)) => {
            let named: HashSet<String> = docs::objects_of_workspace(&conn, ws_id)
                .map_err(|_| integrity("objects unreadable"))?
                .into_iter()
                .map(|o| o.0)
                .collect();
            let present: HashSet<String> = manifest
                .files
                .iter()
                .filter(|f| f.path.starts_with("workspace/objects/"))
                .map(|f| f.sha256.clone())
                .collect();
            if named != present {
                return Err(pair("the workspace objects do not match the profile"));
            }
        }
    }
    Ok(())
}

/// Offline restore (contract section 6). Nothing is written before every check passes; a
/// failure removes only what restore created.
pub fn restore(
    req: &RestoreRequest<'_>,
    hook: Option<&dyn BackupHook>,
) -> Result<ProfileRestoreReport, RestoreError> {
    let backup = req.backup;
    let backup_norm = fsops::normalize(
        &std::fs::canonicalize(backup)
            .map_err(|_| refuse(RestoreRefusal::MalformedManifest, "backup folder missing"))?,
    );
    let backup_meta = std::fs::symlink_metadata(backup)
        .map_err(|_| refuse(RestoreRefusal::MalformedManifest, "backup folder missing"))?;
    if is_reparse(&backup_meta) {
        return Err(refuse(
            RestoreRefusal::ReparsePoint,
            "backup folder is a reparse point",
        ));
    }
    // Step 2 before step 1, so an incompatible backup is reported as such.
    let manifest = read_manifest(backup)?;
    let ws = manifest.workspace.clone();
    let external_included =
        ws.state == WorkspacePartState::Included && ws.kind == Some(WorkspaceKind::External);
    // Step 1.
    let data_dir = fresh_target(req.data_dir, RestoreRefusal::DestinationInvalid)?;
    // An existing empty destination must already be a protected profile root, as the runner
    // requires; restore never changes the permissions of a folder it did not create.
    if Path::new(&data_dir).exists()
        && !matches!(
            apollo_client::profile::validate_existing_profile_root(Path::new(&data_dir)),
            Ok(true)
        )
    {
        return Err(refuse(
            RestoreRefusal::DestinationInvalid,
            "the destination folder is not private to this account",
        ));
    }
    if fsops::overlaps(&data_dir, &backup_norm) {
        return Err(refuse(
            RestoreRefusal::DestinationInvalid,
            "the destination overlaps the backup",
        ));
    }
    let ws_root = match (req.workspace_root, external_included) {
        (None, true) => {
            return Err(refuse(
                RestoreRefusal::WorkspaceRootRequired,
                "the backup includes an external workspace; choose a new --workspace-root",
            ))
        }
        (Some(_), false) => {
            return Err(refuse(
                RestoreRefusal::WorkspaceRootInvalid,
                "this backup has no external workspace to restore",
            ))
        }
        (Some(root), true) => {
            let root = fresh_target(root, RestoreRefusal::WorkspaceRootInvalid)?;
            if Path::new(&root).exists() && !fsops::acl_safe(&root) {
                return Err(refuse(
                    RestoreRefusal::WorkspaceRootInvalid,
                    "other accounts can change files in the workspace folder",
                ));
            }
            if fsops::overlaps(&root, &data_dir) || fsops::overlaps(&root, &backup_norm) {
                return Err(refuse(
                    RestoreRefusal::WorkspaceRootInvalid,
                    "the workspace root overlaps the profile or the backup",
                ));
            }
            Some(root)
        }
        (None, false) => None,
    };
    // Step 3.
    let on_disk = walk_backup(backup)?;
    let listed: HashMap<&str, &ManifestFile> = manifest
        .files
        .iter()
        .map(|f| (f.path.as_str(), f))
        .collect();
    for (path, len) in &on_disk {
        if path == MANIFEST_NAME {
            continue;
        }
        match listed.get(path.as_str()) {
            None => {
                return Err(refuse(
                    RestoreRefusal::UnexpectedFile,
                    "the backup holds a file its manifest does not list",
                ))
            }
            Some(f) if f.bytes != *len => {
                return Err(refuse(
                    RestoreRefusal::MissingFile,
                    "a file has the wrong length",
                ))
            }
            _ => {}
        }
    }
    if manifest
        .files
        .iter()
        .any(|f| !on_disk.contains_key(&f.path))
    {
        return Err(refuse(
            RestoreRefusal::MissingFile,
            "a listed file is missing",
        ));
    }
    // Step 4.
    for f in &manifest.files {
        let p = backup.join(f.path.replace('/', "\\"));
        if hash_with_len(&p).map(|(s, _)| s) != Some(f.sha256.clone()) {
            return Err(refuse(
                RestoreRefusal::DigestMismatch,
                "a file does not match its digest",
            ));
        }
    }
    check_snapshot(&backup.join(STORE_NAME), &manifest)?;

    // Step 5.
    let mut created = Created::default();
    let result = write_restore(
        &manifest,
        backup,
        Path::new(&data_dir),
        ws_root.as_deref().map(Path::new),
        hook,
        &mut created,
    );
    match result {
        Ok(report) => Ok(report),
        Err(e) => {
            created.undo();
            Err(e)
        }
    }
}

fn write_failed(_: impl std::fmt::Debug) -> RestoreError {
    refuse(RestoreRefusal::WriteFailed, "a restore write failed")
}

fn write_restore(
    manifest: &ProfileBackupManifest,
    backup: &Path,
    data_dir: &Path,
    ws_root: Option<&Path>,
    hook: Option<&dyn BackupHook>,
    created: &mut Created,
) -> Result<ProfileRestoreReport, RestoreError> {
    created.protected_dir(data_dir).map_err(write_failed)?;
    for sub in ["runtime", "evidence", "artifacts", "staging"] {
        created
            .protected_dir(&data_dir.join(sub))
            .map_err(write_failed)?;
    }
    created.file(&data_dir.join("runtime").join("owner.lock"));
    let _lock = crate::profile::lock_profile_root(data_dir).map_err(|_| {
        refuse(
            RestoreRefusal::DestinationLocked,
            "another process owns the destination",
        )
    })?;

    let ws = &manifest.workspace;
    let target_ws: Option<PathBuf> = match (ws.state, ws.kind) {
        (WorkspacePartState::Included, Some(WorkspaceKind::PortableDefault)) => {
            Some(data_dir.join("workspace"))
        }
        (WorkspacePartState::Included, Some(WorkspaceKind::External)) => {
            ws_root.map(Path::to_path_buf)
        }
        _ => None,
    };
    if let Some(root) = &target_ws {
        created.protected_dir(root).map_err(write_failed)?;
        for dir in fsops::LAYOUT_DIRS {
            created
                .dir(&root.join(dir.replace('/', "\\")))
                .map_err(write_failed)?;
        }
        fsops::create_layout(root).map_err(write_failed)?;
    }

    let mut bytes = 0;
    let mut done = 0;
    for f in &manifest.files {
        let to = if let Some(rest) = f.path.strip_prefix("workspace/objects/") {
            let root = target_ws.as_ref().ok_or_else(|| write_failed(()))?;
            let sha = rest.rsplit('/').next().unwrap_or_default();
            fsops::object_path(root, sha)
        } else if let Some(rest) = f.path.strip_prefix("workspace/working/") {
            let root = target_ws.as_ref().ok_or_else(|| write_failed(()))?;
            rel_to_path(root, rest)
        } else {
            data_dir.join(f.path.replace('/', "\\"))
        };
        if let Some(parent) = to.parent() {
            created.dir(parent).map_err(write_failed)?;
        }
        let (sha, len) =
            copy_hashed(&backup.join(f.path.replace('/', "\\")), &to, true).map_err(|e| {
                if is_reparse_refusal(&e) {
                    refuse(
                        RestoreRefusal::ReparsePoint,
                        "a backup file became a reparse point",
                    )
                } else {
                    write_failed(e)
                }
            })?;
        created.file(&to);
        if sha != f.sha256 {
            return Err(refuse(
                RestoreRefusal::DigestMismatch,
                "a file changed while restoring",
            ));
        }
        bytes += len;
        done += 1;
        if let Some(h) = hook {
            h.after_restore_file(done).map_err(write_failed)?;
        }
    }

    // Step 6.
    let new_copy = Uuid::new_v4();
    let credential_required = rebind(
        &data_dir.join(STORE_NAME),
        manifest,
        new_copy,
        target_ws.as_deref(),
    )?;
    if let (Some(root), Some(ws_id)) = (&target_ws, ws.workspace_id) {
        created.file(&root.join(fsops::MARKER_NAME));
        fsops::write_marker(
            root,
            ws_id,
            manifest.profile_id,
            new_copy,
            MarkerState::Bound,
            None,
        )
        .map_err(write_failed)?;
    }
    // Step 7: publish.
    created.file(&data_dir.join("profile.json"));
    created.file(&data_dir.join("profile.tmp"));
    crate::profile::write_profile_document(data_dir, manifest.profile_id).map_err(write_failed)?;

    Ok(ProfileRestoreReport {
        backup_id: manifest.backup_id,
        profile_id: manifest.profile_id,
        data_root: fsops::normalize(data_dir),
        schema_version: manifest.schema_version,
        files: manifest.files.len() as u64,
        bytes,
        workspace: RestoreWorkspaceResult {
            state: match ws.state {
                WorkspacePartState::Included => RestoredWorkspaceState::Restored,
                WorkspacePartState::NotIncluded => RestoredWorkspaceState::NotIncluded,
                WorkspacePartState::Unselected => RestoredWorkspaceState::Unselected,
            },
            kind: ws.kind,
            root: target_ws.as_deref().map(fsops::normalize),
        },
        credential_required,
        schedules: SchedulesState::Paused,
    })
}

/// Contract section 6 step 6, in one transaction on the restored store.
fn rebind(
    db: &Path,
    manifest: &ProfileBackupManifest,
    new_copy: Uuid,
    new_root: Option<&Path>,
) -> Result<u64, RestoreError> {
    let mut conn = Connection::open(db).map_err(write_failed)?;
    let tx = conn.transaction().map_err(write_failed)?;
    let mut credential_required = 0;
    if table_exists(&tx, "exec_connections").map_err(write_failed)? {
        let ids: Vec<String> = {
            let mut stmt = tx
                .prepare("SELECT connection_id FROM exec_connections")
                .map_err(write_failed)?;
            let rows = stmt
                .query_map([], |r| r.get::<_, String>(0))
                .map_err(write_failed)?;
            rows.collect::<rusqlite::Result<_>>()
                .map_err(write_failed)?
        };
        for id in &ids {
            tx.execute(
                "UPDATE exec_connections SET credential_configured = 0, credential_binding_id = ?2
                 WHERE connection_id = ?1",
                params![id, Uuid::new_v4().to_string()],
            )
            .map_err(write_failed)?;
        }
        credential_required = ids.len() as u64;
    }
    if manifest.workspace.workspace_id.is_some() {
        match new_root {
            Some(root) => tx.execute(
                "UPDATE workspace_binding SET copy_id = ?1, root = ?2 WHERE singleton = 1",
                params![new_copy.to_string(), fsops::normalize(root)],
            ),
            None => tx.execute(
                "UPDATE workspace_binding SET copy_id = ?1 WHERE singleton = 1",
                params![new_copy.to_string()],
            ),
        }
        .map_err(write_failed)?;
    }
    for (key, value) in [
        ("restored_backup_id", manifest.backup_id.to_string()),
        ("schedules_restore_state", "paused".to_string()),
    ] {
        tx.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )
        .map_err(write_failed)?;
    }
    tx.commit().map_err(write_failed)?;
    Ok(credential_required)
}

/// The excluded categories in contract order (for the CLI summary).
pub fn excluded_categories() -> &'static [ExcludedCategory] {
    &EXCLUDED
}
