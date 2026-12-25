use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::protocol::{Range, Version};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DataEnvelope<T> {
    pub data: T,
}

pub type StatusEnvelope = DataEnvelope<Status>;
pub type CapabilitiesEnvelope = DataEnvelope<Capabilities>;
pub type ShutdownAckEnvelope = DataEnvelope<ShutdownAck>;
pub type AdmissionEnvelope = DataEnvelope<Admission>;
pub type SnapshotEnvelope = DataEnvelope<Snapshot>;
pub type DecisionReceiptEnvelope = DataEnvelope<DecisionReceipt>;
pub type ContentEnvelope = DataEnvelope<Content>;
pub type ProjectRegistrationEnvelope = DataEnvelope<ProjectRegistration>;
pub type ProjectRecordEnvelope = DataEnvelope<ProjectRecord>;
pub type ProjectListEnvelope = DataEnvelope<ProjectList>;
pub type SourceRegistrationEnvelope = DataEnvelope<SourceRegistration>;
pub type SourceRecordEnvelope = DataEnvelope<SourceRecord>;
pub type SourceListEnvelope = DataEnvelope<SourceList>;
pub type GrantRevocationEnvelope = DataEnvelope<GrantRevocation>;
pub type RunSummaryEnvelope = DataEnvelope<RunSummary>;
pub type RunSummaryPageEnvelope = DataEnvelope<RunSummaryPage>;
pub type ErrorEnvelope = DataEnvelope<ErrorBody>;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ErrorEnvelopeOuter {
    pub error: ErrorBody,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Status {
    pub profile_id: Uuid,
    pub instance_id: Uuid,
    pub service_version: String,
    pub protocol_range: Range,
    #[serde(rename = "schema_version")]
    pub schema_version: i64,
    pub started_at: String,
    pub state: ServiceState,
    #[serde(flatten)]
    pub extra: std::collections::BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ServiceState {
    Ready,
    Draining,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ShutdownAck {
    pub profile_id: Uuid,
    pub instance_id: Uuid,
    pub pid: u32,
    pub state: ServiceState,
    pub already_draining: bool,
    #[serde(flatten)]
    pub extra: std::collections::BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Capabilities {
    pub protocol_version: Version,
    pub features: std::collections::BTreeMap<String, bool>,
    pub limits: Limits,
    #[serde(flatten)]
    pub extra: std::collections::BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Limits {
    pub max_request_bytes: i64,
    #[serde(flatten)]
    pub extra: std::collections::BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Discovery {
    pub discovery_version: i64,
    pub scheme: String,
    pub host: String,
    pub port: u16,
    pub profile_id: Uuid,
    pub instance_id: Uuid,
    pub tls_ca_cert_pem: String,
    pub bearer_token: String,
    pub protocol_version: Version,
    pub started_at: String,
    pub pid: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Submit {
    pub project_id: String,
    pub goal: String,
    pub source_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Admission {
    pub task_id: Uuid,
    pub run_id: Uuid,
    pub replayed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(untagged)]
pub enum DecisionResponse {
    Select { action: String, option_id: String },
    Deny { action: String },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DecisionReceipt {
    pub decision_id: Uuid,
    pub run_id: Uuid,
    pub action: String,
    pub replayed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Snapshot {
    pub task_id: Uuid,
    pub run_id: Uuid,
    pub attempt_number: i64,
    pub parent_run_id: Option<Uuid>,
    pub state: RunState,
    pub cancel_requested: bool,
    pub cursor_seq: i64,
    pub min_retained_seq: i64,
    pub decision: Option<DecisionPrompt>,
    pub outcome: Option<Outcome>,
    #[serde(flatten)]
    pub extra: std::collections::BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RunState {
    Queued,
    Running,
    WaitingForInput,
    Verifying,
    Succeeded,
    Failed,
    Cancelled,
    Interrupted,
}

impl RunState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::WaitingForInput => "waiting_for_input",
            Self::Verifying => "verifying",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Interrupted => "interrupted",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "queued" => Some(Self::Queued),
            "running" => Some(Self::Running),
            "waiting_for_input" => Some(Self::WaitingForInput),
            "verifying" => Some(Self::Verifying),
            "succeeded" => Some(Self::Succeeded),
            "failed" => Some(Self::Failed),
            "cancelled" => Some(Self::Cancelled),
            "interrupted" => Some(Self::Interrupted),
            _ => None,
        }
    }

    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Succeeded | Self::Failed | Self::Cancelled | Self::Interrupted
        )
    }

    pub fn can_transition_to(self, next: Self) -> bool {
        matches!(
            (self, next),
            (Self::Queued, Self::Running | Self::Cancelled | Self::Failed)
                | (
                    Self::Running,
                    Self::WaitingForInput
                        | Self::Verifying
                        | Self::Cancelled
                        | Self::Failed
                        | Self::Interrupted
                )
                | (
                    Self::WaitingForInput,
                    Self::Running | Self::Cancelled | Self::Failed
                )
                | (
                    Self::Verifying,
                    Self::Succeeded | Self::Cancelled | Self::Failed | Self::Interrupted
                )
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DecisionPrompt {
    pub decision_id: Uuid,
    pub run_id: Uuid,
    pub kind: String,
    pub option_ids: Vec<String>,
    pub expires_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Outcome {
    pub state: TerminalOutcomeState,
    pub reason: Option<String>,
    pub checks: Vec<Check>,
    pub report: Option<ArtifactRef>,
    pub evidence: Vec<EvidenceRef>,
    #[serde(default)]
    pub reconciliation_required: bool,
    #[serde(flatten)]
    pub extra: std::collections::BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TerminalOutcomeState {
    Succeeded,
    Failed,
    Cancelled,
    Interrupted,
}

impl TerminalOutcomeState {
    pub fn to_run_state(self) -> RunState {
        match self {
            Self::Succeeded => RunState::Succeeded,
            Self::Failed => RunState::Failed,
            Self::Cancelled => RunState::Cancelled,
            Self::Interrupted => RunState::Interrupted,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Check {
    pub code: String,
    pub status: String,
    pub evidence: Vec<EvidenceRef>,
    #[serde(flatten)]
    pub extra: std::collections::BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ArtifactRef {
    pub ref_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EvidenceRef {
    pub ref_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Event {
    pub run_id: Uuid,
    pub seq: i64,
    #[serde(rename = "type")]
    pub event_type: String,
    pub state: RunState,
    pub occurred_at: String,
    #[serde(flatten)]
    pub extra: std::collections::BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Content {
    pub run_id: Uuid,
    pub ref_id: Uuid,
    pub sha256: String,
    pub media_type: String,
    pub encoding: String,
    pub bytes: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ErrorBody {
    pub code: String,
    pub message: String,
    pub details: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RegisterProject {
    pub project_id: String,
    pub scope_root: String,
    pub grant_read: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ProjectRegistration {
    pub project_id: String,
    pub scope_root: String,
    pub replayed: bool,
    #[serde(flatten)]
    pub extra: std::collections::BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ProjectRecord {
    pub project_id: String,
    pub scope_root: Option<String>,
    pub grant_active: bool,
    pub created_at: String,
    pub updated_at: String,
    #[serde(flatten)]
    pub extra: std::collections::BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ProjectList {
    pub projects: Vec<ProjectRecord>,
    #[serde(flatten)]
    pub extra: std::collections::BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RegisterSource {
    pub source_id: String,
    pub path: String,
    pub grant_read: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SourceRegistration {
    pub project_id: String,
    pub source_id: String,
    pub path: String,
    pub registration_rev: i64,
    pub replayed: bool,
    #[serde(flatten)]
    pub extra: std::collections::BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SourceRecord {
    pub project_id: String,
    pub source_id: String,
    pub path: Option<String>,
    pub grant_active: bool,
    pub registration_rev: i64,
    pub created_at: String,
    pub updated_at: String,
    #[serde(flatten)]
    pub extra: std::collections::BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SourceList {
    pub project_id: String,
    pub sources: Vec<SourceRecord>,
    #[serde(flatten)]
    pub extra: std::collections::BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct GrantRevocation {
    pub project_id: String,
    pub source_id: Option<String>,
    pub grant_active: bool,
    pub already_revoked: bool,
    #[serde(flatten)]
    pub extra: std::collections::BTreeMap<String, Value>,
}

/// Bounded display length for authorized goal text in [`RunSummary`].
pub const RUN_SUMMARY_GOAL_MAX_CHARS: usize = 512;

/// Pending decision metadata for an authorized `waiting_for_input` summary (no labels/paths/bytes).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PendingDecisionSummary {
    pub decision_id: Uuid,
    pub kind: String,
    pub option_ids: Vec<String>,
    pub expires_at: String,
}

/// Shared Home/Inbox/Chat/History projection of a run (G1/G3).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RunSummary {
    pub run_id: Uuid,
    pub task_id: Uuid,
    pub attempt_number: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_run_id: Option<Uuid>,
    pub state: RunState,
    pub cancel_requested: bool,
    pub reconciliation_required: bool,
    pub admitted_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settled_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome_reason: Option<String>,
    pub checks: Vec<Check>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report: Option<ArtifactRef>,
    pub evidence: Vec<EvidenceRef>,
    /// Present only while the caller retains current project + effective-source grants.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub submitted_source_ids: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_decision: Option<PendingDecisionSummary>,
    /// Workflow runs only (api-cli "Run progress"): the step that is working, or the last one
    /// that ran, from the durable step records.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<RunProgress>,
    #[serde(flatten)]
    pub extra: std::collections::BTreeMap<String, Value>,
}

/// The active step of a workflow run, or its last dispatched step once none is active.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RunProgress {
    pub step: crate::workflows::StepName,
    pub state: crate::workflows::StepState,
    pub profile_id: String,
    #[serde(flatten)]
    pub extra: std::collections::BTreeMap<String, Value>,
}

/// Opaque cursor page of [`RunSummary`] rows.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RunSummaryPage {
    pub items: Vec<RunSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
    pub has_more: bool,
    #[serde(flatten)]
    pub extra: std::collections::BTreeMap<String, Value>,
}

pub fn round_trip_definition(definition: &str, value: &Value) -> Result<Value, serde_json::Error> {
    let round = |t: Value| -> Result<Value, serde_json::Error> {
        let serialized = serde_json::to_value(t)?;
        Ok(serialized)
    };
    match definition {
        "StatusEnvelope" => {
            let t: StatusEnvelope = serde_json::from_value(value.clone())?;
            round(serde_json::to_value(t)?)
        }
        "CapabilitiesEnvelope" => {
            let t: CapabilitiesEnvelope = serde_json::from_value(value.clone())?;
            round(serde_json::to_value(t)?)
        }
        "ShutdownAckEnvelope" => {
            let t: ShutdownAckEnvelope = serde_json::from_value(value.clone())?;
            round(serde_json::to_value(t)?)
        }
        "Discovery" => {
            let t: Discovery = serde_json::from_value(value.clone())?;
            round(serde_json::to_value(t)?)
        }
        "Submit" => {
            let t: Submit = serde_json::from_value(value.clone())?;
            round(serde_json::to_value(t)?)
        }
        "IdempotencyKey" => {
            let t: String = serde_json::from_value(value.clone())?;
            round(serde_json::to_value(t)?)
        }
        "AdmissionEnvelope" => {
            let t: AdmissionEnvelope = serde_json::from_value(value.clone())?;
            round(serde_json::to_value(t)?)
        }
        "SnapshotEnvelope" => {
            let t: SnapshotEnvelope = serde_json::from_value(value.clone())?;
            round(serde_json::to_value(t)?)
        }
        "Event" => {
            let t: Event = serde_json::from_value(value.clone())?;
            round(serde_json::to_value(t)?)
        }
        "Cursor" => {
            let t: i64 = serde_json::from_value(value.clone())?;
            round(serde_json::to_value(t)?)
        }
        "DecisionResponse" => {
            let t: DecisionResponse = serde_json::from_value(value.clone())?;
            round(serde_json::to_value(t)?)
        }
        "DecisionReceiptEnvelope" => {
            let t: DecisionReceiptEnvelope = serde_json::from_value(value.clone())?;
            round(serde_json::to_value(t)?)
        }
        "ContentEnvelope" => {
            let t: ContentEnvelope = serde_json::from_value(value.clone())?;
            round(serde_json::to_value(t)?)
        }
        "ErrorEnvelope" => {
            let t: ErrorEnvelopeOuter = serde_json::from_value(value.clone())?;
            round(serde_json::to_value(t)?)
        }
        "RegisterProject" => {
            let t: RegisterProject = serde_json::from_value(value.clone())?;
            round(serde_json::to_value(t)?)
        }
        "ProjectRegistrationEnvelope" => {
            let t: ProjectRegistrationEnvelope = serde_json::from_value(value.clone())?;
            round(serde_json::to_value(t)?)
        }
        "ProjectRecordEnvelope" => {
            let t: ProjectRecordEnvelope = serde_json::from_value(value.clone())?;
            round(serde_json::to_value(t)?)
        }
        "ProjectListEnvelope" => {
            let t: ProjectListEnvelope = serde_json::from_value(value.clone())?;
            round(serde_json::to_value(t)?)
        }
        "RegisterSource" => {
            let t: RegisterSource = serde_json::from_value(value.clone())?;
            round(serde_json::to_value(t)?)
        }
        "SourceRegistrationEnvelope" => {
            let t: SourceRegistrationEnvelope = serde_json::from_value(value.clone())?;
            round(serde_json::to_value(t)?)
        }
        "SourceRecordEnvelope" => {
            let t: SourceRecordEnvelope = serde_json::from_value(value.clone())?;
            round(serde_json::to_value(t)?)
        }
        "SourceListEnvelope" => {
            let t: SourceListEnvelope = serde_json::from_value(value.clone())?;
            round(serde_json::to_value(t)?)
        }
        "GrantRevocationEnvelope" => {
            let t: GrantRevocationEnvelope = serde_json::from_value(value.clone())?;
            round(serde_json::to_value(t)?)
        }
        "RunSummaryEnvelope" => {
            let t: RunSummaryEnvelope = serde_json::from_value(value.clone())?;
            round(serde_json::to_value(t)?)
        }
        "RunSummaryPageEnvelope" => {
            let t: RunSummaryPageEnvelope = serde_json::from_value(value.clone())?;
            round(serde_json::to_value(t)?)
        }
        other => Err(serde_json::Error::io(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("unknown definition {other}"),
        ))),
    }
}

pub fn try_parse_definition(definition: &str, value: &Value) -> Result<(), serde_json::Error> {
    match definition {
        "StatusEnvelope" => {
            let _: StatusEnvelope = serde_json::from_value(value.clone())?;
        }
        "CapabilitiesEnvelope" => {
            let _: CapabilitiesEnvelope = serde_json::from_value(value.clone())?;
        }
        "ShutdownAckEnvelope" => {
            let _: ShutdownAckEnvelope = serde_json::from_value(value.clone())?;
        }
        "Discovery" => {
            let _: Discovery = serde_json::from_value(value.clone())?;
        }
        "Submit" => {
            let _: Submit = serde_json::from_value(value.clone())?;
        }
        "IdempotencyKey" => {
            let _: String = serde_json::from_value(value.clone())?;
        }
        "AdmissionEnvelope" => {
            let _: AdmissionEnvelope = serde_json::from_value(value.clone())?;
        }
        "SnapshotEnvelope" => {
            let _: SnapshotEnvelope = serde_json::from_value(value.clone())?;
        }
        "Event" => {
            let _: Event = serde_json::from_value(value.clone())?;
        }
        "Cursor" => {
            let _: i64 = serde_json::from_value(value.clone())?;
        }
        "DecisionResponse" => {
            let _: DecisionResponse = serde_json::from_value(value.clone())?;
        }
        "DecisionReceiptEnvelope" => {
            let _: DecisionReceiptEnvelope = serde_json::from_value(value.clone())?;
        }
        "ContentEnvelope" => {
            let _: ContentEnvelope = serde_json::from_value(value.clone())?;
        }
        "ErrorEnvelope" => {
            let _: ErrorEnvelopeOuter = serde_json::from_value(value.clone())?;
        }
        "RegisterProject" => {
            let _: RegisterProject = serde_json::from_value(value.clone())?;
        }
        "ProjectRegistrationEnvelope" => {
            let _: ProjectRegistrationEnvelope = serde_json::from_value(value.clone())?;
        }
        "ProjectRecordEnvelope" => {
            let _: ProjectRecordEnvelope = serde_json::from_value(value.clone())?;
        }
        "ProjectListEnvelope" => {
            let _: ProjectListEnvelope = serde_json::from_value(value.clone())?;
        }
        "RegisterSource" => {
            let _: RegisterSource = serde_json::from_value(value.clone())?;
        }
        "SourceRegistrationEnvelope" => {
            let _: SourceRegistrationEnvelope = serde_json::from_value(value.clone())?;
        }
        "SourceRecordEnvelope" => {
            let _: SourceRecordEnvelope = serde_json::from_value(value.clone())?;
        }
        "SourceListEnvelope" => {
            let _: SourceListEnvelope = serde_json::from_value(value.clone())?;
        }
        "GrantRevocationEnvelope" => {
            let _: GrantRevocationEnvelope = serde_json::from_value(value.clone())?;
        }
        "RunSummaryEnvelope" => {
            let _: RunSummaryEnvelope = serde_json::from_value(value.clone())?;
        }
        "RunSummaryPageEnvelope" => {
            let _: RunSummaryPageEnvelope = serde_json::from_value(value.clone())?;
        }
        other => {
            return Err(serde_json::Error::io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("unknown definition {other}"),
            )));
        }
    }
    Ok(())
}
