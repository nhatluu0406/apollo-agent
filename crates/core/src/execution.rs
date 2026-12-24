//! Core domain types and pure policy for per-run execution selection (contract v1.1, C6.2).
//!
//! This module owns the shared vocabulary (adapters, destinations, receipts), the typed
//! rejection codes, strict `execution` parsing, account-continuity and material-binding
//! rules, and usage reservation/settlement arithmetic. It has no HTTP, SQLite, process or
//! provider dependencies; the service wires these rules into durable transactions.

use chrono::{DateTime, Datelike, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

use crate::admission::{
    parse_strict_json_object, validate_submit, AdmissionError, MAX_REQUEST_BYTES,
};
use crate::provisioning::validate_opaque_id;
use crate::sources::MAX_SOURCE_BYTES;
use crate::wire::Submit;

pub const SEMANTIC_SUBMIT_EXECUTION_VERSION: i64 = 1;
pub const MAX_PROFILE_REVISION: i64 = 9_007_199_254_740_991;
pub const DEFAULT_MAX_OUTPUT_TOKENS: i64 = 4096;
/// Per-attempt token allowance reserved for each pinned input (`MAX_SOURCE_BYTES / 4`).
pub const SOURCE_TOKEN_ALLOWANCE: i64 = (MAX_SOURCE_BYTES / 4) as i64;

pub const DEST_LOCAL_DETERMINISTIC: &str = "local.deterministic";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AdapterKind {
    #[serde(rename = "cli:codex")]
    CliCodex,
    #[serde(rename = "cli:agy")]
    CliAgy,
    #[serde(rename = "cli:claude")]
    CliClaude,
    #[serde(rename = "cloud:openai")]
    CloudOpenai,
    #[serde(rename = "cloud:gemini")]
    CloudGemini,
    #[serde(rename = "cloud:deepseek")]
    CloudDeepseek,
}

impl AdapterKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::CliCodex => "cli:codex",
            Self::CliAgy => "cli:agy",
            Self::CliClaude => "cli:claude",
            Self::CloudOpenai => "cloud:openai",
            Self::CloudGemini => "cloud:gemini",
            Self::CloudDeepseek => "cloud:deepseek",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        Some(match raw {
            "cli:codex" => Self::CliCodex,
            "cli:agy" => Self::CliAgy,
            "cli:claude" => Self::CliClaude,
            "cloud:openai" => Self::CloudOpenai,
            "cloud:gemini" => Self::CloudGemini,
            "cloud:deepseek" => Self::CloudDeepseek,
            _ => return None,
        })
    }

    pub fn is_cloud(self) -> bool {
        matches!(
            self,
            Self::CloudOpenai | Self::CloudGemini | Self::CloudDeepseek
        )
    }

    /// The only canonical destination an adapter may be bound to.
    pub fn canonical_destination(self) -> &'static str {
        match self {
            Self::CliCodex => "openai.codex.cloud",
            Self::CliAgy => "google.antigravity.cloudcode",
            Self::CliClaude => "anthropic.claude.code",
            Self::CloudOpenai => "openai.api.responses",
            Self::CloudGemini => "google.gemini.api",
            Self::CloudDeepseek => "deepseek.api.chat",
        }
    }

    pub fn meter_unit(self) -> MeterUnit {
        if self.is_cloud() {
            MeterUnit::TokensUsd
        } else {
            MeterUnit::CliRequests
        }
    }

    /// Implicit budget scope for CLI adapters (`cli:<adapter_kind suffix>`).
    pub fn cli_budget_scope(self) -> Option<&'static str> {
        match self {
            Self::CliCodex => Some("cli:codex"),
            Self::CliAgy => Some("cli:agy"),
            Self::CliClaude => Some("cli:claude"),
            _ => None,
        }
    }
}

pub const CANONICAL_DESTINATIONS: [&str; 7] = [
    DEST_LOCAL_DETERMINISTIC,
    "openai.api.responses",
    "openai.codex.cloud",
    "google.antigravity.cloudcode",
    "google.gemini.api",
    "anthropic.claude.code",
    "deepseek.api.chat",
];

pub fn is_canonical_destination(raw: &str) -> bool {
    CANONICAL_DESTINATIONS.contains(&raw)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MeterUnit {
    TokensUsd,
    CliRequests,
}

impl MeterUnit {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::TokensUsd => "tokens_usd",
            Self::CliRequests => "cli_requests",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "tokens_usd" => Some(Self::TokensUsd),
            "cli_requests" => Some(Self::CliRequests),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ControlVerification {
    Verified,
    Unverified,
    Unsupported,
    NotApplicable,
}

impl ControlVerification {
    /// Required controls pass when proven or structurally not applicable.
    pub fn satisfies_requirement(self) -> bool {
        matches!(self, Self::Verified | Self::NotApplicable)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CapabilityState {
    Ready,
    Degraded,
    NotInstalled,
    UnsupportedVersion,
    CapabilityUnknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SignInState {
    SignedIn,
    NotSignedIn,
    AuthUnknown,
    NotApplicable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountStatus {
    Verified,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccountIdentity {
    pub status: AccountStatus,
    pub fingerprint: Option<String>,
}

impl AccountIdentity {
    pub fn unknown() -> Self {
        Self {
            status: AccountStatus::Unknown,
            fingerprint: None,
        }
    }

    pub fn verified(fingerprint: impl Into<String>) -> Self {
        Self {
            status: AccountStatus::Verified,
            fingerprint: Some(fingerprint.into()),
        }
    }

    /// Enforces the schema invariant: `verified` iff a non-empty fingerprint is present.
    pub fn is_well_formed(&self) -> bool {
        match (self.status, self.fingerprint.as_deref()) {
            (AccountStatus::Verified, Some(f)) => (8..=128).contains(&f.len()),
            (AccountStatus::Unknown, None) => true,
            _ => false,
        }
    }
}

/// Account continuity rule (contract 1.4): a previously verified identity fails closed on a
/// fingerprint mismatch or on a drop to `unknown`. An unknown pinned identity proves nothing.
pub fn check_account_continuity(
    pinned: &AccountIdentity,
    current: &AccountIdentity,
) -> Result<(), ExecutionError> {
    if pinned.status != AccountStatus::Verified {
        return Ok(());
    }
    if current.status == AccountStatus::Verified && current.fingerprint == pinned.fingerprint {
        Ok(())
    } else {
        Err(ExecutionError::ExecutionBindingChanged(
            "verified account identity changed or was lost".into(),
        ))
    }
}

/// The material binding of an attempt (contract 1.5). A retry may not retarget it silently.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MaterialBinding {
    pub adapter_kind: String,
    pub destination_id: String,
    pub connection_id: Option<String>,
    pub requested_model: Option<String>,
    pub tool_policy: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExecutionSelection {
    pub profile_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_revision: Option<i64>,
}

impl ExecutionSelection {
    pub fn validate(&self) -> Result<(), AdmissionError> {
        validate_opaque_id("execution.profile_id", &self.profile_id)
            .map_err(|e| AdmissionError::InvalidRequest(e.to_string()))?;
        if let Some(rev) = self.profile_revision {
            if !(1..=MAX_PROFILE_REVISION).contains(&rev) {
                return Err(AdmissionError::InvalidRequest(
                    "execution.profile_revision must be an integer in 1..=9007199254740991".into(),
                ));
            }
        }
        Ok(())
    }
}

/// Strictly parses a `POST /v1/tasks` body negotiated at `1.1`.
///
/// `execution` is optional; explicit `null` is rejected. Every other rule is identical to the
/// v1.0 strict parser (duplicate keys, unknown fields, size and field bounds).
pub fn parse_strict_submit_json_v11(
    bytes: &[u8],
) -> Result<(Submit, Option<ExecutionSelection>), AdmissionError> {
    let mut value = parse_strict_json_object(bytes, MAX_REQUEST_BYTES, "submit")
        .map_err(AdmissionError::InvalidRequest)?;
    let execution = match value.as_object_mut().and_then(|o| o.remove("execution")) {
        None => None,
        Some(Value::Null) => {
            return Err(AdmissionError::InvalidRequest(
                "execution must be omitted rather than null".into(),
            ))
        }
        Some(raw) => {
            let selection: ExecutionSelection = serde_json::from_value(raw).map_err(|err| {
                AdmissionError::InvalidRequest(format!("invalid execution selection: {err}"))
            })?;
            selection.validate()?;
            Some(selection)
        }
    };
    let submit: Submit = serde_json::from_value(value)
        .map_err(|err| AdmissionError::InvalidRequest(format!("invalid submit payload: {err}")))?;
    validate_submit(&submit)?;
    Ok((submit, execution))
}

/// Typed execution rejections. Each maps to one HTTP status and one stable code.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ExecutionError {
    #[error("destination not approved: {0}")]
    DestinationNotApproved(String),
    #[error("not signed in: {0}")]
    NotSignedIn(String),
    #[error("auth status unknown: {0}")]
    AuthStatusUnknown(String),
    #[error("profile not found: {0}")]
    ProfileNotFound(String),
    #[error("profile disabled: {0}")]
    ProfileDisabled(String),
    #[error("profile revision mismatch: {0}")]
    ProfileRevisionMismatch(String),
    #[error("execution binding changed: {0}")]
    ExecutionBindingChanged(String),
    #[error("readiness unknown: {0}")]
    ReadinessUnknown(String),
    #[error("readiness stale: {0}")]
    ReadinessStale(String),
    #[error("capability unavailable: {0}")]
    CapabilityUnavailable(String),
    #[error("control unverified: {0}")]
    ControlUnverified(String),
    #[error("usage cap reached: {0}")]
    UsageCapReached(String),
    #[error("concurrency limit reached: {0}")]
    ConcurrencyLimitReached(String),
    /// Workflow admission (workflows contract section 3): no workspace is selected.
    #[error("workspace unselected: {0}")]
    WorkspaceUnselected(String),
    /// Workflow admission: the bound workspace is not ready.
    #[error("workspace unavailable: {0}")]
    WorkspaceUnavailable(String),
    /// Workflow admission: an active document already holds the report path.
    #[error("path occupied: {0}")]
    PathOccupied(String),
}

impl ExecutionError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::DestinationNotApproved(_) => "destination_not_approved",
            Self::NotSignedIn(_) => "not_signed_in",
            Self::AuthStatusUnknown(_) => "auth_status_unknown",
            Self::ProfileNotFound(_) => "profile_not_found",
            Self::ProfileDisabled(_) => "profile_disabled",
            Self::ProfileRevisionMismatch(_) => "profile_revision_mismatch",
            Self::ExecutionBindingChanged(_) => "execution_binding_changed",
            Self::ReadinessUnknown(_) => "readiness_unknown",
            Self::ReadinessStale(_) => "readiness_stale",
            Self::CapabilityUnavailable(_) => "capability_unavailable",
            Self::ControlUnverified(_) => "control_unverified",
            Self::UsageCapReached(_) => "usage_cap_reached",
            Self::ConcurrencyLimitReached(_) => "concurrency_limit_reached",
            Self::WorkspaceUnselected(_) => "workspace_unselected",
            Self::WorkspaceUnavailable(_) => "workspace_unavailable",
            Self::PathOccupied(_) => "path_occupied",
        }
    }

    pub fn http_status(&self) -> u16 {
        match self {
            Self::DestinationNotApproved(_) => 403,
            Self::ProfileNotFound(_) => 404,
            _ => 409,
        }
    }
}

/// Terminal reasons produced when the pre-dispatch authority check denies a run.
pub fn denial_reason(err: &ExecutionError) -> &'static str {
    err.code()
}

// ---------------------------------------------------------------------------------------------
// Receipt and status wire types (strict, `additionalProperties: false`).
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RequestedIdentity {
    pub adapter_kind: AdapterKind,
    pub destination_id: String,
    pub connection_id: Option<String>,
    pub model: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResolvedIdentity {
    pub adapter_kind: AdapterKind,
    pub adapter_version: Option<String>,
    pub destination_id: String,
    pub endpoint: Option<String>,
    pub model: Option<String>,
    pub model_version: Option<String>,
    pub unknown_fields: Vec<String>,
}

impl ResolvedIdentity {
    /// Builds a resolved identity from adapter evidence only. Unreported values stay `null`
    /// and are listed in `unknown_fields`; nothing is copied from the requested identity.
    pub fn from_evidence(
        adapter_kind: AdapterKind,
        destination_id: &str,
        adapter_version: Option<String>,
        endpoint: Option<String>,
        model: Option<String>,
        model_version: Option<String>,
    ) -> Self {
        let mut unknown_fields = Vec::new();
        if adapter_version.is_none() {
            unknown_fields.push("adapter_version".to_string());
        }
        if endpoint.is_none() {
            unknown_fields.push("endpoint".to_string());
        }
        if model.is_none() {
            unknown_fields.push("model".to_string());
        }
        if model_version.is_none() {
            unknown_fields.push("model_version".to_string());
        }
        Self {
            adapter_kind,
            adapter_version,
            destination_id: destination_id.to_string(),
            endpoint,
            model,
            model_version,
            unknown_fields,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PinnedInput {
    pub source_id: String,
    pub ref_id: uuid::Uuid,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReceiptControls {
    pub working_dir_isolated: ControlVerification,
    pub env_minimized: ControlVerification,
    pub tools_disabled: ControlVerification,
    pub skills_disabled: ControlVerification,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UsageAmounts {
    pub requests: Option<i64>,
    pub input_tokens: Option<i64>,
    pub output_tokens: Option<i64>,
    pub cached_tokens: Option<i64>,
    pub reasoning_tokens: Option<i64>,
    pub total_tokens: Option<i64>,
    pub cost_micros_usd: Option<i64>,
    pub quota_window_percent: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UsageStatus {
    Reserved,
    Reconciled,
    ReconciledEstimated,
    ReconciledUnknown,
    Released,
}

impl UsageStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Reserved => "reserved",
            Self::Reconciled => "reconciled",
            Self::ReconciledEstimated => "reconciled_estimated",
            Self::ReconciledUnknown => "reconciled_unknown",
            Self::Released => "released",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        Some(match raw {
            "reserved" => Self::Reserved,
            "reconciled" => Self::Reconciled,
            "reconciled_estimated" => Self::ReconciledEstimated,
            "reconciled_unknown" => Self::ReconciledUnknown,
            "released" => Self::Released,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MeasurementStatus {
    Reported,
    Partial,
    Missing,
    Estimated,
    Unknown,
    NotApplicable,
}

impl MeasurementStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Reported => "reported",
            Self::Partial => "partial",
            Self::Missing => "missing",
            Self::Estimated => "estimated",
            Self::Unknown => "unknown",
            Self::NotApplicable => "not_applicable",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        Some(match raw {
            "reported" => Self::Reported,
            "partial" => Self::Partial,
            "missing" => Self::Missing,
            "estimated" => Self::Estimated,
            "unknown" => Self::Unknown,
            "not_applicable" => Self::NotApplicable,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UsageReceipt {
    pub reservation_id: uuid::Uuid,
    pub budget_scope: String,
    pub meter_unit: MeterUnit,
    pub status: UsageStatus,
    pub measurement_status: MeasurementStatus,
    pub period_key: String,
    pub reserved: UsageAmounts,
    pub actual: Option<UsageAmounts>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExecutionReceipt {
    pub profile_id: String,
    pub profile_revision: i64,
    pub budget_scope: String,
    pub account_identity: AccountIdentity,
    pub requested: RequestedIdentity,
    pub resolved: ResolvedIdentity,
    pub pinned_inputs: Vec<PinnedInput>,
    pub controls: ReceiptControls,
    pub usage: UsageReceipt,
    pub provider_request_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RequiredControls {
    pub non_interactive: ControlVerification,
    pub structured_output: ControlVerification,
    pub tool_disable_verified: ControlVerification,
    pub skill_disable_verified: ControlVerification,
    pub process_tree_kill_verified: ControlVerification,
    pub sign_in_probe_readonly: ControlVerification,
}

impl RequiredControls {
    /// Controls that must be proven (or not applicable) before a run is admitted or dispatched.
    pub fn first_unproven(&self, adapter: AdapterKind) -> Option<&'static str> {
        let mut required = vec![
            ("non_interactive", self.non_interactive),
            ("structured_output", self.structured_output),
            ("tool_disable_verified", self.tool_disable_verified),
        ];
        if !adapter.is_cloud() {
            required.push(("skill_disable_verified", self.skill_disable_verified));
            required.push((
                "process_tree_kill_verified",
                self.process_tree_kill_verified,
            ));
        }
        required
            .into_iter()
            .find(|(_, v)| !v.satisfies_requirement())
            .map(|(name, _)| name)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadinessState {
    Fresh,
    Stale,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileStatus {
    pub profile_id: String,
    pub profile_revision: i64,
    pub adapter_kind: AdapterKind,
    pub adapter_version: Option<String>,
    pub destination_id: String,
    pub readiness_state: ReadinessState,
    pub checked_at: Option<String>,
    pub expires_at: Option<String>,
    pub account_identity: AccountIdentity,
    pub capability_state: CapabilityState,
    pub sign_in_state: SignInState,
    pub credential_configured: bool,
    pub required_controls: RequiredControls,
    pub unknown_fields: Vec<String>,
}

pub type ProfileStatusEnvelope = crate::wire::DataEnvelope<ProfileStatus>;

/// Optional tightening-only profile caps (contract 1.3).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileSubCaps {
    #[serde(default)]
    pub max_concurrency: Option<i64>,
    #[serde(default)]
    pub period_token_cap: Option<i64>,
    #[serde(default)]
    pub period_cost_micros_usd_cap: Option<i64>,
    #[serde(default)]
    pub period_request_cap: Option<i64>,
}

/// Per-attempt profile bounds (contract 1.3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileBounds {
    pub timeout_ms: i64,
    #[serde(default)]
    pub max_output_tokens: Option<i64>,
    #[serde(default)]
    pub sub_caps: Option<ProfileSubCaps>,
}

impl Default for ProfileBounds {
    fn default() -> Self {
        Self {
            timeout_ms: 120_000,
            max_output_tokens: None,
            sub_caps: None,
        }
    }
}

/// Public `ExecutionProfile` record for one profile revision (contract 1.3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExecutionProfile {
    pub profile_id: String,
    pub profile_revision: i64,
    pub display_name: String,
    pub role_label: String,
    pub adapter_kind: AdapterKind,
    pub destination_id: String,
    pub connection_id: Option<String>,
    pub requested_model: Option<String>,
    pub credential_configured: bool,
    pub budget_scope: String,
    pub tool_policy: String,
    pub bounds: ProfileBounds,
    pub enabled: bool,
}

pub type ExecutionProfileEnvelope = crate::wire::DataEnvelope<ExecutionProfile>;

/// Most profiles one `GET /v1/execution/profiles` returns (contract 1.3a).
pub const PROFILE_LIST_MAX: usize = 256;

/// One active profile and its readiness freshness, without account identity (contract 1.3a).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileListItem {
    pub profile: ExecutionProfile,
    pub readiness_state: ReadinessState,
    /// The code admission would return for the stored probe observation, such as
    /// `control_unverified` or `not_signed_in`; absent when it shows no blocker (1.3a).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked: Option<String>,
}

/// The active revision of each profile, ordered by `profile_id` (contract 1.3a).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileList {
    pub items: Vec<ProfileListItem>,
}

pub type ProfileListEnvelope = crate::wire::DataEnvelope<ProfileList>;

/// Operator request body for `PUT /v1/execution/profiles/{profile_id}` (1.1 additive).
/// Omitted optional fields take service defaults; the destination follows `adapter_kind`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PutExecutionProfile {
    pub adapter_kind: AdapterKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget_scope: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds: Option<ProfileBounds>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
}

/// Public `DestinationApproval` record (contract 2.1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DestinationApproval {
    pub project_id: String,
    pub destination_id: String,
    pub approved: bool,
    pub approved_revision: i64,
    pub updated_at: String,
    pub data_controls_note: Option<String>,
}

pub type DestinationApprovalEnvelope = crate::wire::DataEnvelope<DestinationApproval>;

/// Operator request body for `PUT /v1/projects/{project_id}/destinations/{destination_id}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PutDestinationApproval {
    pub approved: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data_controls_note: Option<String>,
}

fn parse_strict_body<T: serde::de::DeserializeOwned>(
    bytes: &[u8],
    label: &str,
) -> Result<T, String> {
    let value = parse_strict_json_object(bytes, MAX_REQUEST_BYTES, label)?;
    serde_json::from_value(value).map_err(|err| format!("invalid {label} payload: {err}"))
}

/// Strictly parses a profile PUT body (no unknown or duplicate keys) and checks field bounds.
pub fn parse_strict_put_profile_json(bytes: &[u8]) -> Result<PutExecutionProfile, String> {
    let body: PutExecutionProfile = parse_strict_body(bytes, "execution profile")?;
    let bounded = |field: &str, value: &Option<String>, max: usize| match value {
        Some(v) if v.is_empty() || v.len() > max || v.chars().any(char::is_control) => {
            Err(format!("{field} must be 1..={max} printable bytes"))
        }
        _ => Ok(()),
    };
    bounded("display_name", &body.display_name, 128)?;
    bounded("role_label", &body.role_label, 64)?;
    bounded("requested_model", &body.requested_model, 128)?;
    for (field, id) in [
        ("connection_id", &body.connection_id),
        ("budget_scope", &body.budget_scope),
    ] {
        if let Some(id) = id {
            validate_opaque_id(field, id).map_err(|e| e.to_string())?;
        }
    }
    Ok(body)
}

/// Strictly parses a destination approval PUT body.
pub fn parse_strict_put_destination_json(bytes: &[u8]) -> Result<PutDestinationApproval, String> {
    let body: PutDestinationApproval = parse_strict_body(bytes, "destination approval")?;
    if body
        .data_controls_note
        .as_ref()
        .is_some_and(|note| note.len() > 512)
    {
        return Err("data_controls_note must be at most 512 bytes".into());
    }
    Ok(body)
}

// ---------------------------------------------------------------------------------------------
// Usage reservation, caps and settlement.
// ---------------------------------------------------------------------------------------------

/// Reads the v1.1 `execution` receipt carried beside a snapshot (`None` for deterministic or
/// v1.0-projected runs).
pub fn execution_from_snapshot(
    snapshot: &crate::wire::Snapshot,
) -> Result<Option<ExecutionReceipt>, serde_json::Error> {
    match snapshot.extra.get("execution") {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(value) => serde_json::from_value(value.clone()).map(Some),
    }
}

/// UTC `YYYY-MM` budget period pinned at reservation commit time.
pub fn period_key(at: DateTime<Utc>) -> String {
    format!("{:04}-{:02}", at.year(), at.month())
}

/// Adapter-declared USD estimate rates in micro-USD per million tokens. They feed admission
/// caps only; Apollo never embeds live provider prices. An adapter that cannot declare rates
/// leaves the cost of a token reservation unknown, and an applicable cost cap then fails closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CostRates {
    pub input_micros_per_mtok: i64,
    pub output_micros_per_mtok: i64,
}

impl CostRates {
    /// Deterministic ceiling of `input * rate_in + output * rate_out` in micro-USD.
    pub fn estimate_micros(&self, input_tokens: i64, output_tokens: i64) -> i64 {
        let total = (input_tokens.max(0) as i128) * (self.input_micros_per_mtok.max(0) as i128)
            + (output_tokens.max(0) as i128) * (self.output_micros_per_mtok.max(0) as i128);
        let micros = (total + 999_999) / 1_000_000;
        i64::try_from(micros).unwrap_or(i64::MAX)
    }
}

/// Conservative local reservation for one attempt. Caps are admission-control estimates only.
pub fn estimate_reservation(
    meter: MeterUnit,
    goal_chars: usize,
    max_output_tokens: Option<i64>,
    rates: Option<&CostRates>,
) -> UsageAmounts {
    match meter {
        MeterUnit::CliRequests => UsageAmounts {
            requests: Some(1),
            ..UsageAmounts::default()
        },
        MeterUnit::TokensUsd => {
            let input = (goal_chars as i64) / 4 + 1 + 2 * SOURCE_TOKEN_ALLOWANCE;
            let output = max_output_tokens.unwrap_or(DEFAULT_MAX_OUTPUT_TOKENS);
            UsageAmounts {
                requests: Some(1),
                input_tokens: Some(input),
                output_tokens: Some(output),
                total_tokens: Some(input + output),
                cost_micros_usd: rates.map(|r| r.estimate_micros(input, output)),
                ..UsageAmounts::default()
            }
        }
    }
}

/// One scope-or-profile ledger slice used for serialized cap checks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LedgerTotals {
    pub tokens: i64,
    pub cost_micros_usd: i64,
    pub requests: i64,
    pub active_slots: i64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CapLimits {
    pub max_concurrency: Option<i64>,
    pub token_cap: Option<i64>,
    pub cost_cap: Option<i64>,
    pub request_cap: Option<i64>,
}

/// Checks one ledger slice against its limits for a prospective reservation.
pub fn check_caps(
    label: &str,
    totals: LedgerTotals,
    limits: CapLimits,
    reservation: &UsageAmounts,
) -> Result<(), ExecutionError> {
    if let Some(max) = limits.max_concurrency {
        if totals.active_slots >= max {
            return Err(ExecutionError::ConcurrencyLimitReached(format!(
                "{label} concurrency limit {max} reached"
            )));
        }
    }
    if let (Some(cap), Some(res)) = (limits.token_cap, reservation.total_tokens) {
        if totals.tokens.saturating_add(res) > cap {
            return Err(ExecutionError::UsageCapReached(format!(
                "{label} token cap {cap} would be exceeded"
            )));
        }
    }
    if let Some(cap) = limits.cost_cap {
        match reservation.cost_micros_usd {
            Some(res) if totals.cost_micros_usd.saturating_add(res) > cap => {
                return Err(ExecutionError::UsageCapReached(format!(
                    "{label} cost cap {cap} would be exceeded"
                )));
            }
            Some(_) => {}
            // Token-metered reservation without a known estimate: never treat cost as zero.
            None if reservation.total_tokens.is_some() => {
                return Err(ExecutionError::UsageCapReached(format!(
                    "{label} cost cap {cap} cannot be evaluated without a cost estimate"
                )));
            }
            // Request-metered reservations carry no USD meter, so a USD cap is not applicable.
            None => {}
        }
    }
    if let (Some(cap), Some(res)) = (limits.request_cap, reservation.requests) {
        if totals.requests.saturating_add(res) > cap {
            return Err(ExecutionError::UsageCapReached(format!(
                "{label} request cap {cap} would be exceeded"
            )));
        }
    }
    Ok(())
}

/// Usage reported by an adapter for exactly one `(run_id, reservation_id)`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UsageObservation {
    pub measurement: MeasurementStatus,
    pub amounts: UsageAmounts,
}

impl UsageObservation {
    /// A `reported` observation must carry the meter's authoritative figure.
    pub fn is_complete_for(&self, meter: MeterUnit) -> bool {
        match meter {
            MeterUnit::TokensUsd => self.amounts.total_tokens.is_some(),
            MeterUnit::CliRequests => self.amounts.requests.is_some(),
        }
    }
}

/// What durable evidence says about whether an external effect may have started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DispatchEvidence {
    /// No `may_dispatch` marker, or `dispatch_aborted` was committed: zero external effect.
    NeverDispatched,
    /// `may_dispatch` committed and no abort refinement.
    Dispatched,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SettledUsage {
    pub status: UsageStatus,
    pub measurement: MeasurementStatus,
    pub actual: Option<UsageAmounts>,
    pub charge: UsageAmounts,
}

/// Settles one reservation exactly once (contract 3.2 and 3.3).
pub fn settle_usage(
    meter: MeterUnit,
    reserved: &UsageAmounts,
    observation: Option<&UsageObservation>,
    evidence: DispatchEvidence,
) -> SettledUsage {
    let zero = UsageAmounts {
        requests: Some(0),
        total_tokens: Some(0),
        cost_micros_usd: Some(0),
        ..UsageAmounts::default()
    };
    if evidence == DispatchEvidence::NeverDispatched {
        return SettledUsage {
            status: UsageStatus::Released,
            measurement: MeasurementStatus::NotApplicable,
            actual: None,
            charge: zero,
        };
    }
    let reserved_requests = reserved.requests.unwrap_or(1);
    let reserved_cost = reserved.cost_micros_usd.unwrap_or(0);
    // An adapter that cannot observe consumption settles exactly as one with no observation.
    let observation = observation.filter(|obs| obs.measurement != MeasurementStatus::Unknown);
    match observation {
        Some(obs)
            if obs.measurement == MeasurementStatus::Reported && obs.is_complete_for(meter) =>
        {
            let actual = obs.amounts.clone();
            let charge = UsageAmounts {
                requests: Some(actual.requests.unwrap_or(reserved_requests)),
                total_tokens: Some(actual.total_tokens.unwrap_or(0)),
                cost_micros_usd: Some(match actual.cost_micros_usd {
                    Some(cost) => cost,
                    None => reserved_cost,
                }),
                ..UsageAmounts::default()
            };
            SettledUsage {
                status: UsageStatus::Reconciled,
                measurement: MeasurementStatus::Reported,
                actual: Some(actual),
                charge,
            }
        }
        Some(obs) => {
            // Missing or partial: keep the conservative reservation unless the known part exceeds it.
            let known_tokens = obs.amounts.total_tokens.unwrap_or(0);
            let reserved_tokens = reserved.total_tokens.unwrap_or(0);
            let measurement = if obs.measurement == MeasurementStatus::Missing {
                MeasurementStatus::Missing
            } else {
                MeasurementStatus::Partial
            };
            let status = if meter == MeterUnit::CliRequests {
                UsageStatus::ReconciledUnknown
            } else {
                UsageStatus::ReconciledEstimated
            };
            let actual = if obs.measurement == MeasurementStatus::Missing {
                None
            } else {
                Some(obs.amounts.clone())
            };
            SettledUsage {
                status,
                measurement,
                actual,
                charge: UsageAmounts {
                    requests: Some(obs.amounts.requests.unwrap_or(reserved_requests)),
                    total_tokens: Some(reserved_tokens.max(known_tokens)),
                    cost_micros_usd: Some(
                        obs.amounts.cost_micros_usd.unwrap_or(0).max(reserved_cost),
                    ),
                    ..UsageAmounts::default()
                },
            }
        }
        None => SettledUsage {
            status: UsageStatus::ReconciledUnknown,
            measurement: MeasurementStatus::Unknown,
            actual: if meter == MeterUnit::CliRequests {
                Some(UsageAmounts {
                    requests: Some(1),
                    ..UsageAmounts::default()
                })
            } else {
                None
            },
            charge: UsageAmounts {
                requests: Some(reserved_requests),
                total_tokens: Some(reserved.total_tokens.unwrap_or(0)),
                cost_micros_usd: Some(reserved_cost),
                ..UsageAmounts::default()
            },
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn reserved_tokens() -> UsageAmounts {
        estimate_reservation(MeterUnit::TokensUsd, 40, Some(100), None)
    }

    #[test]
    fn strict_v11_submit_rejects_null_unknown_and_duplicate_execution() {
        let ok = br#"{"project_id":"p","goal":"g","source_ids":["a"],"execution":{"profile_id":"openai-compare","profile_revision":3}}"#;
        let (submit, sel) = parse_strict_submit_json_v11(ok).unwrap();
        assert_eq!(submit.project_id, "p");
        assert_eq!(sel.unwrap().profile_revision, Some(3));

        let omitted = br#"{"project_id":"p","goal":"g","source_ids":["a"]}"#;
        assert!(parse_strict_submit_json_v11(omitted).unwrap().1.is_none());

        for bad in [
            &br#"{"project_id":"p","goal":"g","source_ids":["a"],"execution":null}"#[..],
            br#"{"project_id":"p","goal":"g","source_ids":["a"],"execution":{"profile_id":"x","extra":1}}"#,
            br#"{"project_id":"p","goal":"g","source_ids":["a"],"execution":{"profile_id":"x","profile_revision":0}}"#,
            br#"{"project_id":"p","goal":"g","source_ids":["a"],"execution":{"profile_id":"bad id"}}"#,
            br#"{"project_id":"p","goal":"g","source_ids":["a"],"execution":{"profile_id":"x","profile_id":"y"}}"#,
            br#"{"project_id":"p","goal":"g","source_ids":["a"],"execution":"x"}"#,
        ] {
            assert!(
                matches!(
                    parse_strict_submit_json_v11(bad),
                    Err(AdmissionError::InvalidRequest(_))
                ),
                "{}",
                String::from_utf8_lossy(bad)
            );
        }
    }

    #[test]
    fn account_continuity_fails_closed_on_mismatch_or_loss_only_when_verified() {
        let x = AccountIdentity::verified("fingerprint-x");
        let y = AccountIdentity::verified("fingerprint-y");
        let unk = AccountIdentity::unknown();
        assert!(check_account_continuity(&x, &x).is_ok());
        assert!(check_account_continuity(&x, &y).is_err());
        assert!(check_account_continuity(&x, &unk).is_err());
        assert!(check_account_continuity(&unk, &y).is_ok());
        assert!(check_account_continuity(&unk, &unk).is_ok());
        assert!(!AccountIdentity {
            status: AccountStatus::Verified,
            fingerprint: None
        }
        .is_well_formed());
    }

    #[test]
    fn cost_estimate_is_a_deterministic_ceiling_and_unknown_without_rates() {
        let rates = CostRates {
            input_micros_per_mtok: 1_000_000,
            output_micros_per_mtok: 4_000_000,
        };
        assert_eq!(rates.estimate_micros(1, 0), 1);
        assert_eq!(rates.estimate_micros(1_000_000, 1_000_000), 5_000_000);
        let known = estimate_reservation(MeterUnit::TokensUsd, 40, Some(100), Some(&rates));
        let again = estimate_reservation(MeterUnit::TokensUsd, 40, Some(100), Some(&rates));
        assert_eq!(known, again);
        assert!(known.cost_micros_usd.unwrap() > 0);
        assert_eq!(reserved_tokens().cost_micros_usd, None);
        let cli = estimate_reservation(MeterUnit::CliRequests, 10, None, Some(&rates));
        assert_eq!(cli.cost_micros_usd, None);
    }

    #[test]
    fn cost_cap_boundary_and_fail_closed_on_unknown_estimate() {
        let totals = LedgerTotals {
            cost_micros_usd: 90,
            ..LedgerTotals::default()
        };
        let limits = CapLimits {
            cost_cap: Some(100),
            ..CapLimits::default()
        };
        let est = |cost| UsageAmounts {
            requests: Some(1),
            total_tokens: Some(10),
            cost_micros_usd: cost,
            ..UsageAmounts::default()
        };
        assert!(check_caps("scope", totals, limits, &est(Some(10))).is_ok());
        assert!(matches!(
            check_caps("scope", totals, limits, &est(Some(11))),
            Err(ExecutionError::UsageCapReached(_))
        ));
        assert!(matches!(
            check_caps("scope", totals, limits, &est(None)),
            Err(ExecutionError::UsageCapReached(_))
        ));
        let cli = UsageAmounts {
            requests: Some(1),
            ..UsageAmounts::default()
        };
        assert!(check_caps("scope", totals, limits, &cli).is_ok());
    }

    #[test]
    fn settlement_cost_rules() {
        let rates = CostRates {
            input_micros_per_mtok: 1_000_000,
            output_micros_per_mtok: 1_000_000,
        };
        let reserved = estimate_reservation(MeterUnit::TokensUsd, 40, Some(100), Some(&rates));
        let est = reserved.cost_micros_usd.unwrap();
        let obs = |measurement, tokens: Option<i64>, cost: Option<i64>| UsageObservation {
            measurement,
            amounts: UsageAmounts {
                total_tokens: tokens,
                cost_micros_usd: cost,
                ..UsageAmounts::default()
            },
        };
        let settle = |o: Option<&UsageObservation>| {
            settle_usage(
                MeterUnit::TokensUsd,
                &reserved,
                o,
                DispatchEvidence::Dispatched,
            )
        };
        // Reported tokens, unreported cost: keep the reservation, actual cost stays unknown.
        let s = settle(Some(&obs(MeasurementStatus::Reported, Some(5), None)));
        assert_eq!(s.charge.cost_micros_usd, Some(est));
        assert_eq!(s.actual.unwrap().cost_micros_usd, None);
        // Authoritative actual cost is charged exactly, above or below the estimate.
        let s = settle(Some(&obs(
            MeasurementStatus::Reported,
            Some(5),
            Some(est * 3),
        )));
        assert_eq!(s.charge.cost_micros_usd, Some(est * 3));
        let s = settle(Some(&obs(MeasurementStatus::Reported, Some(5), Some(1))));
        assert_eq!(s.charge.cost_micros_usd, Some(1));
        // Partial: the higher of reservation and known cost.
        let s = settle(Some(&obs(MeasurementStatus::Partial, None, Some(1))));
        assert_eq!(s.charge.cost_micros_usd, Some(est));
        let s = settle(Some(&obs(MeasurementStatus::Partial, None, Some(est + 7))));
        assert_eq!(s.charge.cost_micros_usd, Some(est + 7));
        // No observation keeps the reservation; never dispatched releases it.
        assert_eq!(settle(None).charge.cost_micros_usd, Some(est));
        let released = settle_usage(
            MeterUnit::TokensUsd,
            &reserved,
            None,
            DispatchEvidence::NeverDispatched,
        );
        assert_eq!(released.charge.cost_micros_usd, Some(0));
    }

    #[test]
    fn period_key_is_utc_year_month() {
        let t = Utc.with_ymd_and_hms(2026, 12, 31, 23, 59, 59).unwrap();
        assert_eq!(period_key(t), "2026-12");
        let t = Utc.with_ymd_and_hms(2027, 1, 1, 0, 0, 0).unwrap();
        assert_eq!(period_key(t), "2027-01");
    }

    #[test]
    fn settlement_covers_released_reported_estimated_and_unknown() {
        let reserved = reserved_tokens();
        let released = settle_usage(
            MeterUnit::TokensUsd,
            &reserved,
            None,
            DispatchEvidence::NeverDispatched,
        );
        assert_eq!(released.status, UsageStatus::Released);
        assert!(released.actual.is_none());
        assert_eq!(released.charge.total_tokens, Some(0));

        let reported = UsageObservation {
            measurement: MeasurementStatus::Reported,
            amounts: UsageAmounts {
                total_tokens: Some(reserved.total_tokens.unwrap() + 500),
                ..UsageAmounts::default()
            },
        };
        let s = settle_usage(
            MeterUnit::TokensUsd,
            &reserved,
            Some(&reported),
            DispatchEvidence::Dispatched,
        );
        assert_eq!(s.status, UsageStatus::Reconciled);
        assert_eq!(
            s.charge.total_tokens,
            Some(reserved.total_tokens.unwrap() + 500)
        );
        assert!(s.actual.unwrap().total_tokens.is_some());

        let missing = UsageObservation {
            measurement: MeasurementStatus::Missing,
            amounts: UsageAmounts::default(),
        };
        let s = settle_usage(
            MeterUnit::TokensUsd,
            &reserved,
            Some(&missing),
            DispatchEvidence::Dispatched,
        );
        assert_eq!(s.status, UsageStatus::ReconciledEstimated);
        assert_eq!(s.charge.total_tokens, reserved.total_tokens);
        assert!(s.actual.is_none());

        let s = settle_usage(
            MeterUnit::TokensUsd,
            &reserved,
            None,
            DispatchEvidence::Dispatched,
        );
        assert_eq!(s.status, UsageStatus::ReconciledUnknown);
        assert_eq!(s.measurement, MeasurementStatus::Unknown);
        assert_eq!(s.charge.total_tokens, reserved.total_tokens);

        let cli_reserved = estimate_reservation(MeterUnit::CliRequests, 10, None, None);
        let s = settle_usage(
            MeterUnit::CliRequests,
            &cli_reserved,
            None,
            DispatchEvidence::Dispatched,
        );
        assert_eq!(s.status, UsageStatus::ReconciledUnknown);
        let unobservable = UsageObservation {
            measurement: MeasurementStatus::Unknown,
            amounts: UsageAmounts::default(),
        };
        assert_eq!(
            settle_usage(
                MeterUnit::CliRequests,
                &cli_reserved,
                Some(&unobservable),
                DispatchEvidence::Dispatched,
            ),
            s,
            "an unknown observation settles as no observation"
        );
        assert_eq!(s.actual.unwrap().requests, Some(1));
        assert_eq!(s.charge.requests, Some(1));
    }

    #[test]
    fn caps_enforce_scope_tokens_requests_and_concurrency() {
        let reservation = reserved_tokens();
        let totals = LedgerTotals {
            tokens: 10,
            requests: 1,
            active_slots: 0,
            ..LedgerTotals::default()
        };
        let roomy = CapLimits {
            token_cap: Some(10 + reservation.total_tokens.unwrap()),
            max_concurrency: Some(1),
            ..CapLimits::default()
        };
        assert!(check_caps("scope", totals, roomy, &reservation).is_ok());
        let tight = CapLimits {
            token_cap: Some(10 + reservation.total_tokens.unwrap() - 1),
            ..CapLimits::default()
        };
        assert_eq!(
            check_caps("scope", totals, tight, &reservation)
                .unwrap_err()
                .code(),
            "usage_cap_reached"
        );
        let busy = LedgerTotals {
            active_slots: 1,
            ..totals
        };
        assert_eq!(
            check_caps("scope", busy, roomy, &reservation)
                .unwrap_err()
                .code(),
            "concurrency_limit_reached"
        );
        let req_cap = CapLimits {
            request_cap: Some(1),
            ..CapLimits::default()
        };
        assert_eq!(
            check_caps("scope", totals, req_cap, &reservation)
                .unwrap_err()
                .code(),
            "usage_cap_reached"
        );
    }

    #[test]
    fn resolved_identity_never_copies_requested_values() {
        let r = ResolvedIdentity::from_evidence(
            AdapterKind::CloudOpenai,
            "openai.api.responses",
            None,
            Some("https://api.openai.com/v1/responses".into()),
            None,
            None,
        );
        assert_eq!(r.model, None);
        assert_eq!(
            r.unknown_fields,
            vec!["adapter_version", "model", "model_version"]
        );
    }

    #[test]
    fn controls_gate_requires_cli_tree_kill_but_not_for_cloud() {
        let controls = RequiredControls {
            non_interactive: ControlVerification::Verified,
            structured_output: ControlVerification::Verified,
            tool_disable_verified: ControlVerification::Verified,
            skill_disable_verified: ControlVerification::NotApplicable,
            process_tree_kill_verified: ControlVerification::Unverified,
            sign_in_probe_readonly: ControlVerification::Unverified,
        };
        assert_eq!(controls.first_unproven(AdapterKind::CloudOpenai), None);
        assert_eq!(
            controls.first_unproven(AdapterKind::CliCodex),
            Some("process_tree_kill_verified")
        );
    }

    #[test]
    fn canonical_destinations_match_adapters() {
        for kind in [
            AdapterKind::CliCodex,
            AdapterKind::CliAgy,
            AdapterKind::CliClaude,
            AdapterKind::CloudOpenai,
            AdapterKind::CloudGemini,
            AdapterKind::CloudDeepseek,
        ] {
            assert!(is_canonical_destination(kind.canonical_destination()));
            assert_eq!(AdapterKind::parse(kind.as_str()), Some(kind));
        }
    }
}
