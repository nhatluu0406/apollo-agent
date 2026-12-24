//! R1.0a profile backup and restore wire types (`contracts/v1/profile-backup.md`).
//!
//! Requests and the manifest reject unknown fields: a restore never trusts a field it does not
//! understand. The semantic rules of contract section 5 live in [`check_semantics`].

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::documents::WorkspaceKind;

pub const MANIFEST_FORMAT: &str = "apollo.profile-backup";
pub const MANIFEST_NAME: &str = "profile-manifest.json";
pub const STORE_NAME: &str = "state.sqlite";
pub const DIAGNOSTICS_PREF_NAME: &str = "diagnostics.pref";
/// Profile backups expire 10 minutes after planning, like workspace plans.
pub const PLAN_TTL_SECS: i64 = 600;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ExcludedCategory {
    Credentials,
    Logs,
    Runtime,
    Webview,
    Staging,
}

pub const EXCLUDED: [ExcludedCategory; 5] = [
    ExcludedCategory::Credentials,
    ExcludedCategory::Logs,
    ExcludedCategory::Runtime,
    ExcludedCategory::Webview,
    ExcludedCategory::Staging,
];

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WorkspacePartState {
    Included,
    NotIncluded,
    Unselected,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ProfileBackupPlanRequest {
    pub destination_root: String,
    pub include_workspace: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkspacePart {
    pub state: WorkspacePartState,
    pub kind: Option<WorkspaceKind>,
    pub workspace_id: Option<Uuid>,
    pub bytes: u64,
    pub objects: u64,
    pub files: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProfileBackupPlan {
    pub plan_id: Uuid,
    pub profile_id: Uuid,
    pub destination_root: String,
    pub profile_bytes: u64,
    pub profile_files: u64,
    pub workspace: WorkspacePart,
    pub bytes: u64,
    pub requires_review: bool,
    pub excluded: Vec<ExcludedCategory>,
    pub created_at: String,
    pub expires_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CreateProfileBackup {
    pub plan_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewed_bytes: Option<u64>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BackupOpState {
    Running,
    Committed,
    Failed,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BackupOpPhase {
    Snapshot,
    Copying,
    Verifying,
    Done,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BackupOpErrorCode {
    TargetUnwritable,
    DigestMismatch,
    FileMissing,
    Interrupted,
    ReparsePoint,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BackupOpError {
    pub code: BackupOpErrorCode,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProfileBackupOperation {
    pub operation_id: Uuid,
    pub plan_id: Uuid,
    pub state: BackupOpState,
    pub phase: BackupOpPhase,
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub files_done: u64,
    pub files_total: u64,
    pub backup_name: Option<String>,
    pub error: Option<BackupOpError>,
    pub started_at: String,
    pub finished_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ManifestFile {
    pub path: String,
    pub bytes: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ManifestWorkspace {
    pub state: WorkspacePartState,
    pub kind: Option<WorkspaceKind>,
    pub workspace_id: Option<Uuid>,
    pub copy_id: Option<Uuid>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RestorePolicy {
    pub schedules: SchedulesState,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SchedulesState {
    Paused,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ProfileBackupManifest {
    pub format: String,
    pub format_version: u32,
    pub backup_id: Uuid,
    pub profile_id: Uuid,
    pub schema_version: i64,
    pub service_version: String,
    pub created_at: String,
    pub workspace: ManifestWorkspace,
    pub files: Vec<ManifestFile>,
    pub excluded: Vec<ExcludedCategory>,
    pub restore: RestorePolicy,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RestoredWorkspaceState {
    Restored,
    NotIncluded,
    Unselected,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RestoreWorkspaceResult {
    pub state: RestoredWorkspaceState,
    pub kind: Option<WorkspaceKind>,
    pub root: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProfileRestoreReport {
    pub backup_id: Uuid,
    pub profile_id: Uuid,
    pub data_root: String,
    pub schema_version: i64,
    pub files: u64,
    pub bytes: u64,
    pub workspace: RestoreWorkspaceResult,
    pub credential_required: u64,
    pub schedules: SchedulesState,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BusyReason {
    ActiveRuns,
    WorkspaceOperation,
    BackupRunning,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RestoreRefusal {
    UnknownFormat,
    NewerSchema,
    MalformedManifest,
    MalformedPath,
    ReparsePoint,
    MissingFile,
    UnexpectedFile,
    DigestMismatch,
    IntegrityFailed,
    MismatchedPair,
    DestinationInvalid,
    DestinationNotEmpty,
    DestinationLocked,
    WorkspaceRootRequired,
    WorkspaceRootInvalid,
    WriteFailed,
}

impl RestoreRefusal {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::UnknownFormat => "unknown_format",
            Self::NewerSchema => "newer_schema",
            Self::MalformedManifest => "malformed_manifest",
            Self::MalformedPath => "malformed_path",
            Self::ReparsePoint => "reparse_point",
            Self::MissingFile => "missing_file",
            Self::UnexpectedFile => "unexpected_file",
            Self::DigestMismatch => "digest_mismatch",
            Self::IntegrityFailed => "integrity_failed",
            Self::MismatchedPair => "mismatched_pair",
            Self::DestinationInvalid => "destination_invalid",
            Self::DestinationNotEmpty => "destination_not_empty",
            Self::DestinationLocked => "destination_locked",
            Self::WorkspaceRootRequired => "workspace_root_required",
            Self::WorkspaceRootInvalid => "workspace_root_invalid",
            Self::WriteFailed => "write_failed",
        }
    }
}

/// The top-level included names of contract section 2.
const PREFIXES: [&str; 4] = [
    "evidence/",
    "artifacts/",
    "workspace/objects/",
    "workspace/working/",
];

/// Contract section 5, rule 2, for one path: relative, `/`-separated, no empty, `.` or `..`
/// segment, no Windows-reserved character, and under an included name.
pub fn backup_path_ok(path: &str) -> bool {
    if path.is_empty() || path.len() > 1024 {
        return false;
    }
    if path == STORE_NAME || path == DIAGNOSTICS_PREF_NAME {
        return true;
    }
    let Some(prefix) = PREFIXES.iter().find(|p| path.starts_with(**p)) else {
        return false;
    };
    let rest = &path[prefix.len()..];
    !rest.is_empty()
        && rest.split('/').all(|seg| {
            !seg.is_empty()
                && seg != "."
                && seg != ".."
                && !seg.ends_with('.')
                && !seg.ends_with(' ')
                && !seg.chars().any(|c| {
                    matches!(c, '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || (c as u32) < 0x20
                })
        })
}

impl ProfileBackupManifest {
    /// Contract section 5, rule 2.
    pub fn check(&self) -> Result<(), String> {
        let mut seen = HashSet::new();
        let mut stores = 0;
        for f in &self.files {
            if !backup_path_ok(&f.path) {
                return Err(format!("malformed path: {}", f.path.len()));
            }
            if !seen.insert(f.path.to_ascii_lowercase()) {
                return Err("paths are unique case-insensitively".into());
            }
            if f.path == STORE_NAME {
                stores += 1;
            }
            if f.path.starts_with("workspace/")
                && self.workspace.state != WorkspacePartState::Included
            {
                return Err("workspace files appear only when the workspace is included".into());
            }
            if let Some(rest) = f.path.strip_prefix("workspace/objects/") {
                let parts: Vec<&str> = rest.split('/').collect();
                if parts.len() != 2
                    || parts[1] != f.sha256
                    || !f.sha256.starts_with(parts[0])
                    || parts[0].len() != 2
                {
                    return Err("an object is stored under its own digest".into());
                }
            }
        }
        if stores != 1 {
            return Err("the manifest lists the store snapshot exactly once".into());
        }
        Ok(())
    }
}

fn parse<T: serde::de::DeserializeOwned>(value: &Value) -> Result<T, String> {
    serde_json::from_value(value.clone()).map_err(|e| e.to_string())
}

/// Applies contract section 5 to a value that already passed the schema.
pub fn check_semantics(definition: &str, value: &Value) -> Result<(), String> {
    match definition {
        "ProfileBackupPlan" => {
            let p: ProfileBackupPlan = parse(value)?;
            let ws = &p.workspace;
            let external_included = ws.state == WorkspacePartState::Included
                && ws.kind == Some(WorkspaceKind::External);
            if p.requires_review != external_included {
                return Err("only an included external workspace requires size review".into());
            }
            if p.bytes != p.profile_bytes + ws.bytes {
                return Err("bytes is the profile part plus the workspace part".into());
            }
            match ws.state {
                WorkspacePartState::Unselected => {
                    if ws.kind.is_some() || ws.workspace_id.is_some() || ws.bytes != 0 {
                        return Err("an unselected workspace has no kind, identity or bytes".into());
                    }
                }
                _ => {
                    if ws.kind.is_none() || ws.workspace_id.is_none() {
                        return Err("a bound workspace names its kind and identity".into());
                    }
                }
            }
            if ws.state == WorkspacePartState::NotIncluded
                && ws.kind == Some(WorkspaceKind::PortableDefault)
            {
                return Err("the portable default workspace is always included".into());
            }
            Ok(())
        }
        "ProfileBackupManifest" => parse::<ProfileBackupManifest>(value)?.check(),
        "ProfileBackupOperation" => {
            let o: ProfileBackupOperation = parse(value)?;
            match o.state {
                BackupOpState::Committed
                    if o.phase != BackupOpPhase::Done
                        || o.bytes_done != o.bytes_total
                        || o.error.is_some()
                        || o.finished_at.is_none() =>
                {
                    Err("a committed backup is done, complete and has no error".into())
                }
                BackupOpState::Failed if o.error.is_none() || o.finished_at.is_none() => {
                    Err("a failed backup names its error".into())
                }
                BackupOpState::Running if o.error.is_some() || o.finished_at.is_some() => {
                    Err("a running backup has neither an error nor a finish time".into())
                }
                _ => Ok(()),
            }
        }
        _ => Ok(()),
    }
}

/// Parses `value` as `definition` and serializes it again (contract example round trip).
pub fn round_trip(definition: &str, value: &Value) -> Result<Value, String> {
    fn rt<T: Serialize + serde::de::DeserializeOwned>(value: &Value) -> Result<Value, String> {
        serde_json::to_value(parse::<T>(value)?).map_err(|e| e.to_string())
    }
    match definition {
        "ProfileBackupPlanRequest" => rt::<ProfileBackupPlanRequest>(value),
        "ProfileBackupPlan" => rt::<ProfileBackupPlan>(value),
        "CreateProfileBackup" => rt::<CreateProfileBackup>(value),
        "ProfileBackupOperation" => rt::<ProfileBackupOperation>(value),
        "ProfileBackupManifest" => rt::<ProfileBackupManifest>(value),
        "ProfileRestoreReport" => rt::<ProfileRestoreReport>(value),
        "ProfileBackupError" => Ok(value.clone()),
        other => Err(format!("unknown definition {other}")),
    }
}
