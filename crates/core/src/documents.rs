//! FD1.1 workspace and document revision wire types.
//!
//! The contract is `contracts/v1/documents.md`, with schemas in `documents.schema.json`. These types
//! round-trip every accepted example, and [`check_semantics`] applies the rules that JSON Schema cannot
//! express (section 9 of the contract). FD1.2 owns the store and service behavior.

use std::collections::{BTreeMap, HashSet};

use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use uuid::Uuid;

type Extra = BTreeMap<String, Value>;

// ---------------------------------------------------------------- workspace

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceKind {
    PortableDefault,
    External,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WorkspaceTarget {
    PortableDefault,
    External { root: String },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceState {
    Unselected,
    Ready,
    Unavailable,
    Busy,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceSetup {
    FirstUse,
    ExistingProfile,
    Complete,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum UnavailableReason {
    Missing,
    NotDirectory,
    ReparsePoint,
    NotLocal,
    Unwritable,
    AclUnsafe,
    MarkerMissing,
    MarkerMismatch,
}

/// Root validation failures (section 2.5) plus the two marker outcomes a check reports.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CheckReason {
    NotLocal,
    ReparsePoint,
    NotDirectory,
    DriveRoot,
    InsideProfile,
    ContainsProfile,
    OverlapsProject,
    Unwritable,
    AclUnsafe,
    NotEmpty,
    UnknownWorkspace,
    ForeignProfile,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BindingEnd {
    StartNew,
    Reuse,
    Locate,
    Relocate,
    Restore,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PreviousBinding {
    pub workspace_id: Uuid,
    pub copy_id: Uuid,
    pub kind: WorkspaceKind,
    pub root: String,
    pub ended_at: String,
    pub ended_by: BindingEnd,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OperationKind {
    Relocate,
    Restore,
    Backup,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OperationState {
    Running,
    Committed,
    Failed,
    Cancelled,
    Abandoned,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OperationPhase {
    Copying,
    Verifying,
    Switching,
    Done,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OperationProgress {
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub objects_done: u64,
    pub objects_total: u64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OperationErrorCode {
    DigestMismatch,
    ObjectMissing,
    TargetUnwritable,
    TargetNotEmpty,
    SourceUnavailable,
    DestinationFull,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OperationError {
    pub code: OperationErrorCode,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WorkspaceOperation {
    pub operation_id: Uuid,
    pub kind: OperationKind,
    pub state: OperationState,
    pub phase: OperationPhase,
    pub workspace_id: Uuid,
    pub source_root: Option<String>,
    pub target_root: String,
    pub started_at: String,
    pub finished_at: Option<String>,
    pub progress: OperationProgress,
    pub cancellable: bool,
    pub error: Option<OperationError>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WorkspaceStatus {
    pub state: WorkspaceState,
    pub workspace_id: Option<Uuid>,
    pub copy_id: Option<Uuid>,
    pub kind: Option<WorkspaceKind>,
    pub root: Option<String>,
    pub binding_rev: u64,
    pub reason: Option<UnavailableReason>,
    pub setup: WorkspaceSetup,
    pub portable_default_root: String,
    pub operation: Option<WorkspaceOperation>,
    pub previous: Vec<PreviousBinding>,
    pub checked_at: String,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceCheck {
    pub target: WorkspaceTarget,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Create,
    Reuse,
    Rejected,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Existing {
    None,
    Own,
    Foreign,
    Unrecognized,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CandidateSummary {
    pub collections: u64,
    pub documents: u64,
    pub revisions: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WorkspaceCandidate {
    pub target: WorkspaceTarget,
    pub root: String,
    pub verdict: Verdict,
    pub existing: Existing,
    pub workspace_id: Option<Uuid>,
    pub reason: Option<CheckReason>,
    pub free_bytes: Option<u64>,
    pub summary: Option<CandidateSummary>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SelectMode {
    Create,
    Reuse,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SelectWorkspace {
    pub target: WorkspaceTarget,
    pub mode: SelectMode,
    pub expected_binding_rev: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct LocateWorkspace {
    pub root: String,
    pub expected_binding_rev: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RelocateWorkspace {
    pub target: WorkspaceTarget,
    pub expected_binding_rev: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WorkspaceSelection {
    pub workspace_id: Uuid,
    pub copy_id: Uuid,
    pub kind: WorkspaceKind,
    pub root: String,
    pub binding_rev: u64,
    pub created: bool,
    pub unavailable_revisions: u64,
    pub replayed: bool,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct BackupPlanRequest {
    pub destination_root: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BackupPlan {
    pub plan_id: Uuid,
    pub workspace_id: Uuid,
    pub kind: WorkspaceKind,
    pub destination_root: String,
    pub bytes: u64,
    pub documents: u64,
    pub revisions: u64,
    pub objects: u64,
    pub requires_review: bool,
    pub created_at: String,
    pub expires_at: String,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CreateBackup {
    pub plan_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewed_bytes: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RestoreWorkspace {
    pub backup_root: String,
    pub target: WorkspaceTarget,
    pub expected_binding_rev: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct BackupManifest {
    pub format: String,
    pub format_version: u32,
    pub schema_version: i64,
    pub service_version: String,
    pub workspace_id: Uuid,
    pub profile_id: Uuid,
    pub source_copy_id: Uuid,
    pub created_at: String,
    pub consistency_binding_rev: u64,
    pub documents: u64,
    pub revisions: u64,
    pub objects: u64,
    pub bytes: u64,
    pub metadata_sha256: String,
    pub objects_sha256: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MarkerState {
    Pending,
    Staging,
    Bound,
    Retired,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceMarker {
    pub format: String,
    pub format_version: u32,
    pub workspace_id: Uuid,
    pub profile_id: Uuid,
    pub copy_id: Uuid,
    pub state: MarkerState,
    pub operation_id: Option<Uuid>,
    pub written_at: String,
}

// ---------------------------------------------------------------- documents

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CollectionKind {
    PersonalFiles,
    ProjectFiles,
    Knowledge,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CollectionRole {
    Wiki,
    Digest,
    Reports,
    Documents,
    Knowledge,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CollectionScope {
    Personal,
    Project { project_id: String },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Collection {
    pub collection_id: Uuid,
    pub workspace_id: Uuid,
    pub kind: CollectionKind,
    pub role: CollectionRole,
    pub scope: CollectionScope,
    pub path: String,
    pub created_at: String,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CollectionList {
    pub items: Vec<Collection>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Creator {
    User,
    Attempt { run_id: Uuid },
    ExternalEdit { observed_at: String },
    BackupRestore { operation_id: Uuid },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Author {
    User,
    Agent,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Section {
    pub anchor: String,
    pub author: Author,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Template {
    pub template_id: String,
    pub version: u32,
}

/// The grant in force when evidence was captured. It never authorizes a read by itself.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum GrantAtCapture {
    ProjectSource {
        project_id: String,
        source_id: String,
        registration_rev: u64,
    },
    Project {
        project_id: String,
    },
    WorkspaceCollection {
        workspace_id: Uuid,
        collection_id: Uuid,
    },
}

/// Exact revision reference. It never carries a path.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RevisionRef {
    pub collection_id: Uuid,
    pub document_id: Uuid,
    pub revision: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RunEvidence {
    pub ref_id: Uuid,
    pub sha256: String,
    pub run_id: Uuid,
    pub captured_at: String,
    pub media_type: String,
    pub grant: GrantAtCapture,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RevisionEvidence {
    pub ref_id: Uuid,
    pub sha256: String,
    pub origin: RevisionRef,
    pub captured_at: String,
    pub media_type: String,
    pub grant: GrantAtCapture,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DocumentEvidenceRef {
    SourceSnapshot(RunEvidence),
    CheckInput(RunEvidence),
    DocumentRevision(RevisionEvidence),
}

impl DocumentEvidenceRef {
    fn digest_ok(&self) -> bool {
        match self {
            Self::DocumentRevision(e) => e.sha256 == e.origin.sha256,
            Self::SourceSnapshot(_) | Self::CheckInput(_) => true,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceKind {
    SourceSnapshot,
    CheckInput,
    DocumentRevision,
}

/// The identity that a redacted revision keeps for each evidence reference.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EvidenceIdentity {
    pub ref_id: Uuid,
    pub sha256: String,
    pub kind: EvidenceKind,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(untagged)]
pub enum RevisionEvidenceItem {
    Full(DocumentEvidenceRef),
    Identity(EvidenceIdentity),
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Revision {
    pub document_id: Uuid,
    pub collection_id: Uuid,
    pub revision: u64,
    pub parent_revision: Option<u64>,
    pub restored_from: Option<u64>,
    pub sha256: String,
    pub byte_length: u64,
    pub media_type: String,
    pub creator: Creator,
    pub redacted: bool,
    pub sections: Option<Vec<Section>>,
    pub evidence: Vec<RevisionEvidenceItem>,
    pub template: Option<Template>,
    pub created_at: String,
    #[serde(flatten)]
    pub extra: Extra,
}

fn parent_ok(revision: u64, parent: Option<u64>) -> bool {
    match parent {
        None => revision == 1,
        Some(p) => revision > 1 && p == revision - 1,
    }
}

impl Revision {
    pub fn check(&self) -> Result<(), String> {
        if !parent_ok(self.revision, self.parent_revision) {
            return Err("parent_revision must be revision - 1, or null for revision 1".into());
        }
        if matches!(self.restored_from, Some(r) if r >= self.revision) {
            return Err("restored_from must precede the revision".into());
        }
        let mut anchors = HashSet::new();
        for section in self.sections.iter().flatten() {
            if !anchors.insert(section.anchor.as_str()) {
                return Err("section anchors must be unique".into());
            }
        }
        for item in &self.evidence {
            if let RevisionEvidenceItem::Full(e) = item {
                if !e.digest_ok() {
                    return Err("document_revision evidence must carry its origin digest".into());
                }
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RevisionHead {
    pub revision: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DocumentState {
    Active,
    Trashed,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Document {
    pub document_id: Uuid,
    pub collection_id: Uuid,
    pub slug: Option<String>,
    pub path: Option<String>,
    pub aliases: Option<Vec<String>>,
    pub state: DocumentState,
    pub head: RevisionHead,
    pub redacted: bool,
    pub created_at: String,
    pub updated_at: String,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Page<T> {
    pub items: Vec<T>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
    pub has_more: bool,
    #[serde(flatten)]
    pub extra: Extra,
}

pub type DocumentPage = Page<Document>;
pub type RevisionPage = Page<Revision>;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CreateDocument {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slug: Option<String>,
    pub encoding: String,
    pub bytes: String,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct WriteRevision {
    pub expected_parent: u64,
    pub encoding: String,
    pub bytes: String,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RestoreRevision {
    pub revision: u64,
    pub expected_parent: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RevisionReceipt {
    pub document_id: Uuid,
    pub collection_id: Uuid,
    pub revision: u64,
    pub parent_revision: Option<u64>,
    pub sha256: String,
    pub restored_from: Option<u64>,
    pub external_edit_recorded: Option<u64>,
    pub replayed: bool,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RevisionContent {
    pub document_id: Uuid,
    pub revision: u64,
    pub sha256: String,
    pub media_type: String,
    pub encoding: String,
    pub bytes: String,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EdgeSource {
    pub document_id: Uuid,
    pub revision: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EdgeTarget {
    /// `revision` and `sha256` are both set for an exact revision, or both null for the head.
    Document {
        document_id: Uuid,
        revision: Option<u64>,
        sha256: Option<String>,
    },
    Unresolved {
        slug: String,
    },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EdgeKind {
    Link,
    Citation,
    DerivedFrom,
    Contradicts,
    PromotedFrom,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LinkEdge {
    pub from: EdgeSource,
    pub to: EdgeTarget,
    pub edge: EdgeKind,
    pub anchor: Option<String>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EdgeList {
    pub items: Vec<LinkEdge>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DocumentsErrorBody {
    pub code: String,
    pub message: String,
    pub details: serde_json::Map<String, Value>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DocumentsError {
    pub error: DocumentsErrorBody,
    #[serde(flatten)]
    pub extra: Extra,
}

// ---------------------------------------------------------------- dispatch

fn decoded_digest_matches(bytes: &str, sha256: &str) -> Result<(), String> {
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(bytes.as_bytes())
        .map_err(|e| format!("bytes are not base64: {e}"))?;
    let actual: String = Sha256::digest(&decoded)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if actual == sha256 {
        Ok(())
    } else {
        Err("sha256 must match the decoded bytes".into())
    }
}

fn parse<T: serde::de::DeserializeOwned>(value: &Value) -> Result<T, String> {
    serde_json::from_value(value.clone()).map_err(|e| e.to_string())
}

macro_rules! definitions {
    ($definition:expr, $value:expr, $body:ident) => {
        match $definition {
            "WorkspaceStatus" => $body!(WorkspaceStatus, $value),
            "WorkspaceOperation" => $body!(WorkspaceOperation, $value),
            "WorkspaceCheck" => $body!(WorkspaceCheck, $value),
            "WorkspaceCandidate" => $body!(WorkspaceCandidate, $value),
            "SelectWorkspace" => $body!(SelectWorkspace, $value),
            "LocateWorkspace" => $body!(LocateWorkspace, $value),
            "RelocateWorkspace" => $body!(RelocateWorkspace, $value),
            "WorkspaceSelection" => $body!(WorkspaceSelection, $value),
            "BackupPlanRequest" => $body!(BackupPlanRequest, $value),
            "BackupPlan" => $body!(BackupPlan, $value),
            "CreateBackup" => $body!(CreateBackup, $value),
            "RestoreWorkspace" => $body!(RestoreWorkspace, $value),
            "BackupManifest" => $body!(BackupManifest, $value),
            "WorkspaceMarker" => $body!(WorkspaceMarker, $value),
            "Collection" => $body!(Collection, $value),
            "CollectionList" => $body!(CollectionList, $value),
            "RevisionRef" => $body!(RevisionRef, $value),
            "DocumentEvidenceRef" => $body!(DocumentEvidenceRef, $value),
            "Revision" => $body!(Revision, $value),
            "Document" => $body!(Document, $value),
            "DocumentPage" => $body!(DocumentPage, $value),
            "RevisionPage" => $body!(RevisionPage, $value),
            "CreateDocument" => $body!(CreateDocument, $value),
            "WriteRevision" => $body!(WriteRevision, $value),
            "RestoreRevision" => $body!(RestoreRevision, $value),
            "RevisionReceipt" => $body!(RevisionReceipt, $value),
            "RevisionContent" => $body!(RevisionContent, $value),
            "LinkEdge" => $body!(LinkEdge, $value),
            "EdgeList" => $body!(EdgeList, $value),
            "DocumentsError" => $body!(DocumentsError, $value),
            other => Err(format!("no Rust type for documents definition {other}")),
        }
    };
}

/// Parse `value` as `definition` and serialize it again.
pub fn round_trip(definition: &str, value: &Value) -> Result<Value, String> {
    macro_rules! rt {
        ($t:ty, $v:expr) => {
            parse::<$t>($v).and_then(|t| serde_json::to_value(t).map_err(|e| e.to_string()))
        };
    }
    definitions!(definition, value, rt)
}

/// Apply the semantic rules of contract section 9 to a value that already passed the schema.
pub fn check_semantics(definition: &str, value: &Value) -> Result<(), String> {
    match definition {
        "Revision" => parse::<Revision>(value)?.check(),
        "RevisionReceipt" => {
            let r: RevisionReceipt = parse(value)?;
            if !parent_ok(r.revision, r.parent_revision) {
                return Err("parent_revision must be revision - 1, or null for revision 1".into());
            }
            if matches!(r.external_edit_recorded, Some(e) if e >= r.revision) {
                return Err("external_edit_recorded must precede the revision".into());
            }
            Ok(())
        }
        "DocumentEvidenceRef" => {
            if parse::<DocumentEvidenceRef>(value)?.digest_ok() {
                Ok(())
            } else {
                Err("document_revision evidence must carry its origin digest".into())
            }
        }
        "WorkspaceStatus" => {
            let s: WorkspaceStatus = parse(value)?;
            let mut copies = HashSet::new();
            for entry in &s.previous {
                if Some(entry.copy_id) == s.copy_id || !copies.insert(entry.copy_id) {
                    return Err(
                        "previous bindings must name distinct copies other than the current one"
                            .into(),
                    );
                }
            }
            Ok(())
        }
        "BackupPlan" => {
            let p: BackupPlan = parse(value)?;
            if p.requires_review == (p.kind == WorkspaceKind::External) {
                Ok(())
            } else {
                Err("only an external workspace backup requires size review".into())
            }
        }
        "CreateDocument" => {
            let c: CreateDocument = parse(value)?;
            decoded_digest_matches(&c.bytes, &c.sha256)
        }
        "WriteRevision" => {
            let w: WriteRevision = parse(value)?;
            decoded_digest_matches(&w.bytes, &w.sha256)
        }
        "RevisionContent" => {
            let c: RevisionContent = parse(value)?;
            decoded_digest_matches(&c.bytes, &c.sha256)
        }
        "RestoreRevision" => {
            let r: RestoreRevision = parse(value)?;
            if r.revision < r.expected_parent {
                Ok(())
            } else {
                Err("restore must name an earlier revision than the head".into())
            }
        }
        _ => Ok(()),
    }
}
