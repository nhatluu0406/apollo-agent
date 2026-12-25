//! Durable execution selection state (contract v1.1, C6.2): profiles, budget scopes,
//! connections, destination approvals, readiness, per-attempt receipts, the single-transaction
//! `may_dispatch` linearization point and the usage ledger.
//!
//! Every mutation here is one SQLite writer transaction. Terminal usage settlement is swept
//! inside the same transaction that makes a run terminal, so ledger and run state never diverge.

use std::path::Path;
use std::sync::atomic::Ordering;

use apollo_core::execution::{
    check_account_continuity, check_caps, estimate_reservation, period_key, settle_usage,
    AccountIdentity, AccountStatus, AdapterKind, CapLimits, CapabilityState, ControlVerification,
    DispatchEvidence, ExecutionError, ExecutionReceipt, ExecutionSelection, LedgerTotals,
    MaterialBinding, MeasurementStatus, MeterUnit, PinnedInput, ProfileStatus, ReadinessState,
    ReceiptControls, RequestedIdentity, RequiredControls, ResolvedIdentity, SignInState,
    UsageAmounts, UsageObservation, UsageReceipt, UsageStatus,
};
use apollo_core::runs::RunError;
use apollo_core::wire::{Outcome, RunState, Snapshot, TerminalOutcomeState};
use chrono::{DateTime, SecondsFormat, Utc};
use rusqlite::{params, OptionalExtension};
use uuid::Uuid;

use super::{
    check_run_grants_active_in_tx, read_snapshot_in_tx, run_immediate_run_tx, run_read_tx,
    StateStore,
};
use crate::execution::{
    EffectProbe, ProbeObservation, ProfileBounds, ProfileRecord, READINESS_TTL_SECS,
};

pub(crate) mod workflow;

pub(super) const V7_SQL: &str = "
CREATE TABLE IF NOT EXISTS exec_budget_scopes (
    budget_scope TEXT PRIMARY KEY,
    revision INTEGER NOT NULL,
    max_concurrency INTEGER NOT NULL,
    period_token_cap INTEGER,
    period_cost_micros_usd_cap INTEGER,
    period_request_cap INTEGER
);
CREATE TABLE IF NOT EXISTS exec_connections (
    connection_id TEXT PRIMARY KEY,
    destination_id TEXT NOT NULL,
    budget_scope TEXT NOT NULL REFERENCES exec_budget_scopes(budget_scope),
    credential_revision INTEGER NOT NULL,
    credential_configured INTEGER NOT NULL,
    credential_binding_id TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS exec_profiles (
    profile_id TEXT NOT NULL,
    profile_revision INTEGER NOT NULL,
    display_name TEXT NOT NULL,
    role_label TEXT NOT NULL,
    adapter_kind TEXT NOT NULL,
    destination_id TEXT NOT NULL,
    connection_id TEXT,
    requested_model TEXT,
    budget_scope TEXT NOT NULL,
    tool_policy TEXT NOT NULL,
    bounds_json TEXT NOT NULL,
    enabled INTEGER NOT NULL,
    created_at TEXT NOT NULL,
    PRIMARY KEY (profile_id, profile_revision)
);
CREATE TABLE IF NOT EXISTS exec_destination_approvals (
    project_id TEXT NOT NULL,
    destination_id TEXT NOT NULL,
    approved INTEGER NOT NULL,
    approved_revision INTEGER NOT NULL,
    updated_at TEXT NOT NULL,
    data_controls_note TEXT,
    PRIMARY KEY (project_id, destination_id)
);
CREATE TABLE IF NOT EXISTS exec_readiness (
    profile_id TEXT PRIMARY KEY,
    adapter_kind TEXT NOT NULL,
    observation_json TEXT NOT NULL,
    fingerprint TEXT NOT NULL,
    checked_at TEXT NOT NULL,
    expires_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS run_executions (
    run_id TEXT PRIMARY KEY REFERENCES runs(run_id),
    profile_id TEXT NOT NULL,
    profile_revision INTEGER NOT NULL,
    revision_pinned INTEGER NOT NULL,
    adapter_kind TEXT NOT NULL,
    destination_id TEXT NOT NULL,
    connection_id TEXT,
    requested_model TEXT,
    tool_policy TEXT NOT NULL,
    budget_scope TEXT NOT NULL,
    account_status TEXT NOT NULL,
    account_fingerprint TEXT,
    readiness_fingerprint TEXT NOT NULL,
    controls_json TEXT NOT NULL,
    resolved_json TEXT,
    provider_request_id TEXT,
    may_dispatch_at TEXT,
    dispatch_aborted_at TEXT,
    effect_state TEXT NOT NULL DEFAULT 'none'
        CHECK (effect_state IN ('none', 'dispatched', 'unresolved', 'resolved')),
    created_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS exec_usage_reservations (
    reservation_id TEXT PRIMARY KEY,
    run_id TEXT NOT NULL UNIQUE REFERENCES runs(run_id),
    budget_scope TEXT NOT NULL,
    profile_id TEXT NOT NULL,
    period_key TEXT NOT NULL,
    meter_unit TEXT NOT NULL,
    status TEXT NOT NULL,
    measurement_status TEXT NOT NULL,
    reserved_json TEXT NOT NULL,
    actual_json TEXT,
    charge_tokens INTEGER NOT NULL,
    charge_cost_micros INTEGER NOT NULL,
    charge_requests INTEGER NOT NULL,
    slot_held INTEGER NOT NULL,
    created_at TEXT NOT NULL,
    settled_at TEXT
);
CREATE INDEX IF NOT EXISTS exec_usage_scope_period
    ON exec_usage_reservations (budget_scope, period_key);
CREATE TABLE IF NOT EXISTS exec_usage_observations (
    run_id TEXT NOT NULL,
    reservation_id TEXT NOT NULL,
    observation_json TEXT NOT NULL,
    observed_at TEXT NOT NULL,
    PRIMARY KEY (run_id, reservation_id)
);
CREATE TABLE IF NOT EXISTS exec_usage_audit (
    audit_id INTEGER PRIMARY KEY AUTOINCREMENT,
    run_id TEXT NOT NULL,
    reservation_id TEXT NOT NULL,
    kind TEXT NOT NULL,
    observation_json TEXT NOT NULL,
    recorded_at TEXT NOT NULL
);
INSERT INTO meta (key, value) VALUES ('db_schema_version', '7')
    ON CONFLICT(key) DO UPDATE SET value = excluded.value;
";

fn rfc3339(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Secs, true)
}

fn internal(context: &str, err: impl std::fmt::Display) -> RunError {
    RunError::Internal(format!("{context}: {err}"))
}

/// Contract ranges for the optional `ProfileBounds` / `ProfileSubCaps` values.
fn validate_optional_bounds(bounds: &ProfileBounds) -> Result<(), RunError> {
    const MAX_SAFE: i64 = 9_007_199_254_740_991;
    let check = |field: &str, value: Option<i64>, max: i64| match value {
        Some(v) if !(1..=max).contains(&v) => Err(RunError::InvalidRequest(format!(
            "{field} must be in 1..={max}"
        ))),
        _ => Ok(()),
    };
    check("max_output_tokens", bounds.max_output_tokens, 1_000_000)?;
    if let Some(caps) = &bounds.sub_caps {
        check("sub_caps.max_concurrency", caps.max_concurrency, 16)?;
        check("sub_caps.period_token_cap", caps.period_token_cap, MAX_SAFE)?;
        check(
            "sub_caps.period_cost_micros_usd_cap",
            caps.period_cost_micros_usd_cap,
            MAX_SAFE,
        )?;
        check(
            "sub_caps.period_request_cap",
            caps.period_request_cap,
            MAX_SAFE,
        )?;
    }
    Ok(())
}

/// Admission failure inside the shared submit/retry transaction.
pub(crate) enum AdmitFailure {
    Execution(ExecutionError),
    Internal(String),
}

impl From<ExecutionError> for AdmitFailure {
    fn from(err: ExecutionError) -> Self {
        Self::Execution(err)
    }
}

impl From<RunError> for AdmitFailure {
    fn from(err: RunError) -> Self {
        match err {
            RunError::Execution(e) => Self::Execution(e),
            other => Self::Internal(other.to_string()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BudgetScopeRecord {
    pub budget_scope: String,
    pub revision: i64,
    pub max_concurrency: i64,
    pub period_token_cap: Option<i64>,
    pub period_cost_micros_usd_cap: Option<i64>,
    pub period_request_cap: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectionRecord {
    pub connection_id: String,
    pub destination_id: String,
    pub budget_scope: String,
    pub credential_revision: i64,
    pub credential_configured: bool,
}

#[derive(Debug, Clone)]
pub struct ProfileInput {
    pub profile_id: String,
    pub display_name: String,
    pub role_label: String,
    pub adapter_kind: AdapterKind,
    pub connection_id: Option<String>,
    pub requested_model: Option<String>,
    /// Required for CLI profiles that do not declare a connection (defaults to `cli:<kind>`).
    pub budget_scope: Option<String>,
    pub bounds: ProfileBounds,
    pub enabled: bool,
}

impl ProfileInput {
    pub fn new(profile_id: &str, adapter_kind: AdapterKind) -> Self {
        Self {
            profile_id: profile_id.to_string(),
            display_name: profile_id.to_string(),
            role_label: "general".to_string(),
            adapter_kind,
            connection_id: None,
            requested_model: None,
            budget_scope: None,
            bounds: ProfileBounds::default(),
            enabled: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DestinationApprovalRecord {
    pub project_id: String,
    pub destination_id: String,
    pub approved: bool,
    pub approved_revision: i64,
    pub updated_at: String,
    pub data_controls_note: Option<String>,
}

/// Why the pre-dispatch authority check denied a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthorityLoss {
    Stop,
    GrantRevoked,
    DestinationNotApproved,
}

impl AuthorityLoss {
    pub fn terminal(self) -> (RunState, &'static str) {
        match self {
            Self::Stop => (RunState::Cancelled, "stop_requested"),
            Self::GrantRevoked => (RunState::Failed, "grant_revoked"),
            Self::DestinationNotApproved => (RunState::Failed, "destination_not_approved"),
        }
    }
}

/// Facts the executor needs to dispatch one selected attempt.
#[derive(Debug, Clone)]
pub struct ExecDispatchInfo {
    pub profile: ProfileRecord,
    pub dispatched: bool,
    /// Readiness digest pinned at admission; the adapter re-checks it before input handoff.
    pub readiness_fingerprint: String,
}

#[derive(Debug, Clone)]
#[allow(clippy::large_enum_variant)]
pub enum DispatchDecision {
    /// `may_dispatch` committed; `profile` is the revision pinned at admission and
    /// `pinned_adapter_version` the version of the readiness record that matched it.
    Authorized {
        profile: ProfileRecord,
        pinned_adapter_version: Option<String>,
    },
    /// The run was settled in the same transaction; reservation released.
    Denied {
        state: RunState,
        reason: &'static str,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObservationOutcome {
    Recorded,
    Duplicate,
    /// Late or conflicting observation retained only in the audit trail.
    Audited,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LedgerSnapshot {
    pub tokens: i64,
    pub cost_micros_usd: i64,
    pub requests: i64,
    pub active_slots: i64,
}

fn map_profile_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<ProfileRecord> {
    let adapter: String = r.get(4)?;
    let bounds_json: String = r.get(10)?;
    Ok(ProfileRecord {
        profile_id: r.get(0)?,
        profile_revision: r.get(1)?,
        display_name: r.get(2)?,
        role_label: r.get(3)?,
        adapter_kind: AdapterKind::parse(&adapter).ok_or_else(|| {
            rusqlite::Error::FromSqlConversionFailure(
                4,
                rusqlite::types::Type::Text,
                "unknown adapter_kind".into(),
            )
        })?,
        destination_id: r.get(5)?,
        connection_id: r.get(6)?,
        requested_model: r.get(7)?,
        budget_scope: r.get(8)?,
        tool_policy: r.get(9)?,
        bounds: serde_json::from_str(&bounds_json).map_err(|e| {
            rusqlite::Error::FromSqlConversionFailure(10, rusqlite::types::Type::Text, Box::new(e))
        })?,
        enabled: r.get::<_, i64>(11)? != 0,
    })
}

const PROFILE_COLUMNS: &str = "profile_id, profile_revision, display_name, role_label, adapter_kind,
     destination_id, connection_id, requested_model, budget_scope, tool_policy, bounds_json, enabled";

fn load_profile_in_tx(
    tx: &rusqlite::Transaction<'_>,
    profile_id: &str,
    revision: Option<i64>,
) -> Result<Option<ProfileRecord>, RunError> {
    let sql_latest = format!(
        "SELECT {PROFILE_COLUMNS} FROM exec_profiles WHERE profile_id = ?1
         ORDER BY profile_revision DESC LIMIT 1"
    );
    let sql_exact = format!(
        "SELECT {PROFILE_COLUMNS} FROM exec_profiles WHERE profile_id = ?1 AND profile_revision = ?2"
    );
    match revision {
        None => tx.query_row(&sql_latest, params![profile_id], map_profile_row),
        Some(rev) => tx.query_row(&sql_exact, params![profile_id, rev], map_profile_row),
    }
    .optional()
    .map_err(|e| internal("load execution profile", e))
}

fn load_scope_in_tx(
    tx: &rusqlite::Transaction<'_>,
    scope: &str,
) -> Result<Option<BudgetScopeRecord>, RunError> {
    tx.query_row(
        "SELECT budget_scope, revision, max_concurrency, period_token_cap,
                period_cost_micros_usd_cap, period_request_cap
         FROM exec_budget_scopes WHERE budget_scope = ?1",
        params![scope],
        |r| {
            Ok(BudgetScopeRecord {
                budget_scope: r.get(0)?,
                revision: r.get(1)?,
                max_concurrency: r.get(2)?,
                period_token_cap: r.get(3)?,
                period_cost_micros_usd_cap: r.get(4)?,
                period_request_cap: r.get(5)?,
            })
        },
    )
    .optional()
    .map_err(|e| internal("load budget scope", e))
}

fn load_connection_in_tx(
    tx: &rusqlite::Transaction<'_>,
    connection_id: &str,
) -> Result<Option<ConnectionRecord>, RunError> {
    tx.query_row(
        "SELECT connection_id, destination_id, budget_scope, credential_revision, credential_configured
         FROM exec_connections WHERE connection_id = ?1",
        params![connection_id],
        |r| {
            Ok(ConnectionRecord {
                connection_id: r.get(0)?,
                destination_id: r.get(1)?,
                budget_scope: r.get(2)?,
                credential_revision: r.get(3)?,
                credential_configured: r.get::<_, i64>(4)? != 0,
            })
        },
    )
    .optional()
    .map_err(|e| internal("load connection", e))
}

fn destination_approved_in_tx(
    tx: &rusqlite::Transaction<'_>,
    project_id: &str,
    destination_id: &str,
) -> Result<bool, RunError> {
    let approved: Option<i64> = tx
        .query_row(
            "SELECT approved FROM exec_destination_approvals
             WHERE project_id = ?1 AND destination_id = ?2",
            params![project_id, destination_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| internal("load destination approval", e))?;
    Ok(approved.unwrap_or(0) != 0)
}

struct ReadinessRow {
    adapter_kind: String,
    observation: ProbeObservation,
    fingerprint: String,
    checked_at: String,
    expires_at: String,
}

fn load_readiness_in_tx(
    tx: &rusqlite::Transaction<'_>,
    profile_id: &str,
) -> Result<Option<ReadinessRow>, RunError> {
    let row: Option<(String, String, String, String, String)> = tx
        .query_row(
            "SELECT adapter_kind, observation_json, fingerprint, checked_at, expires_at
             FROM exec_readiness WHERE profile_id = ?1",
            params![profile_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()
        .map_err(|e| internal("load readiness", e))?;
    row.map(
        |(adapter_kind, json, fingerprint, checked_at, expires_at)| {
            let observation: ProbeObservation =
                serde_json::from_str(&json).map_err(|e| internal("decode readiness", e))?;
            Ok(ReadinessRow {
                adapter_kind,
                observation,
                fingerprint,
                checked_at,
                expires_at,
            })
        },
    )
    .transpose()
}

/// Contract §4.3.1 / §4.3.6 / XF-03: an unqualified `cli:agy` or `cli:claude` image skips
/// diagnostic child launches so its version cannot be observed (`CapabilityUnknown`), yet
/// admission and pre-dispatch rechecks must still return `control_unverified` while reserving
/// `capability_unavailable` for below-minimum versions and other capability failures.
/// One listed profile: its active revision, readiness freshness and admission blocker (1.3a).
pub type ListedProfile = (ProfileRecord, ReadinessState, Option<&'static str>);

/// What the stored observation alone says about dispatch: the code admission and the pre-dispatch
/// recheck return for it, or `None` when it shows no blocker. Freshness, the binding and
/// connections are checked separately.
fn observation_blocker(kind: AdapterKind, observation: &ProbeObservation) -> Option<&'static str> {
    if unqualified_cli_image_without_diagnostics(kind, observation) {
        return Some("control_unverified");
    }
    if observation.capability_state != CapabilityState::Ready {
        return Some("capability_unavailable");
    }
    if observation.required_controls.first_unproven(kind).is_some() {
        return Some("control_unverified");
    }
    match observation.sign_in_state {
        SignInState::NotSignedIn => Some("not_signed_in"),
        SignInState::AuthUnknown => Some("auth_status_unknown"),
        _ => None,
    }
}

fn unqualified_cli_image_without_diagnostics(
    kind: AdapterKind,
    observation: &ProbeObservation,
) -> bool {
    matches!(kind, AdapterKind::CliAgy | AdapterKind::CliClaude)
        && observation.capability_state == CapabilityState::CapabilityUnknown
        && observation
            .unknown_fields
            .iter()
            .any(|f| f == "qualified_build")
        && observation.required_controls.first_unproven(kind).is_some()
}

fn readiness_is_fresh(row: &ReadinessRow, now: DateTime<Utc>) -> bool {
    DateTime::parse_from_rfc3339(&row.expires_at)
        .map(|exp| exp.with_timezone(&Utc) > now)
        .unwrap_or(false)
}

fn ledger_in_tx(
    tx: &rusqlite::Transaction<'_>,
    scope: &str,
    period: &str,
    profile_id: Option<&str>,
) -> Result<LedgerTotals, RunError> {
    let (tokens, cost, requests): (i64, i64, i64) = tx
        .query_row(
            "SELECT COALESCE(SUM(charge_tokens), 0), COALESCE(SUM(charge_cost_micros), 0),
                    COALESCE(SUM(charge_requests), 0)
             FROM (SELECT budget_scope, period_key, profile_id, charge_tokens,
                          charge_cost_micros, charge_requests
                   FROM exec_usage_reservations
                   UNION ALL
                   SELECT budget_scope, period_key, profile_id, charge_tokens,
                          charge_cost_micros, charge_requests
                   FROM wf_steps)
             WHERE budget_scope = ?1 AND period_key = ?2 AND (?3 IS NULL OR profile_id = ?3)",
            params![scope, period, profile_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .map_err(|e| internal("sum usage ledger", e))?;
    let slots: i64 = tx
        .query_row(
            // A run holds at most one slot per scope: reviewed report steps run in sequence.
            "SELECT COUNT(DISTINCT run_id)
             FROM (SELECT run_id, budget_scope, profile_id, slot_held
                   FROM exec_usage_reservations
                   UNION ALL
                   SELECT run_id, budget_scope, profile_id, slot_held FROM wf_steps)
             WHERE budget_scope = ?1 AND slot_held = 1 AND (?2 IS NULL OR profile_id = ?2)",
            params![scope, profile_id],
            |r| r.get(0),
        )
        .map_err(|e| internal("count scope slots", e))?;
    Ok(LedgerTotals {
        tokens,
        cost_micros_usd: cost,
        requests,
        active_slots: slots,
    })
}

struct PriorExecution {
    profile_id: String,
    profile_revision: i64,
    revision_pinned: bool,
    binding: MaterialBinding,
    account: AccountIdentity,
}

fn load_prior_execution_in_tx(
    tx: &rusqlite::Transaction<'_>,
    run_id: &str,
) -> Result<Option<PriorExecution>, RunError> {
    tx.query_row(
        "SELECT profile_id, profile_revision, revision_pinned, adapter_kind, destination_id,
                connection_id, requested_model, tool_policy, account_status, account_fingerprint
         FROM run_executions WHERE run_id = ?1",
        params![run_id],
        |r| {
            let status: String = r.get(8)?;
            Ok(PriorExecution {
                profile_id: r.get(0)?,
                profile_revision: r.get(1)?,
                revision_pinned: r.get::<_, i64>(2)? != 0,
                binding: MaterialBinding {
                    adapter_kind: r.get(3)?,
                    destination_id: r.get(4)?,
                    connection_id: r.get(5)?,
                    requested_model: r.get(6)?,
                    tool_policy: r.get(7)?,
                },
                account: AccountIdentity {
                    status: if status == "verified" {
                        AccountStatus::Verified
                    } else {
                        AccountStatus::Unknown
                    },
                    fingerprint: r.get(9)?,
                },
            })
        },
    )
    .optional()
    .map_err(|e| internal("load prior execution", e))
}

/// Exact context for admitting one selected attempt (submit or retry) in the shared tx.
pub(super) struct AdmitContext<'a> {
    pub run_id: &'a str,
    pub project_id: &'a str,
    pub goal_chars: usize,
    pub now: DateTime<Utc>,
}

pub(super) enum AdmitMode<'a> {
    Submit(&'a ExecutionSelection),
    /// Retry of a task whose previous attempt (`prior_run_id`) was a selected run.
    Retry {
        prior_run_id: &'a str,
    },
}

fn controls_for_admission(adapter: AdapterKind, required: &RequiredControls) -> ReceiptControls {
    ReceiptControls {
        working_dir_isolated: if adapter.is_cloud() {
            ControlVerification::NotApplicable
        } else {
            ControlVerification::Unverified
        },
        env_minimized: if adapter.is_cloud() {
            ControlVerification::NotApplicable
        } else {
            ControlVerification::Unverified
        },
        tools_disabled: required.tool_disable_verified,
        skills_disabled: if adapter.is_cloud() {
            ControlVerification::NotApplicable
        } else {
            required.skill_disable_verified
        },
    }
}

/// Returns `Ok(true)` when the prior attempt of a task was a selected run (retry must bind).
pub(super) fn run_has_execution_in_tx(
    tx: &rusqlite::Transaction<'_>,
    run_id: &str,
) -> Result<bool, RunError> {
    let n: i64 = tx
        .query_row(
            "SELECT COUNT(*) FROM run_executions WHERE run_id = ?1",
            params![run_id],
            |r| r.get(0),
        )
        .map_err(|e| internal("probe run execution", e))?;
    Ok(n > 0)
}

/// Admission steps 5 and 6 for one profile: project destination approval and fresh local
/// readiness with proven controls, sign-in and (for a retry) account continuity.
fn check_destination_and_readiness_in_tx(
    tx: &rusqlite::Transaction<'_>,
    project_id: &str,
    profile: &ProfileRecord,
    now: DateTime<Utc>,
    prior: Option<&PriorExecution>,
) -> Result<ReadinessRow, AdmitFailure> {
    // (5) project destination approval.
    if !destination_approved_in_tx(tx, project_id, &profile.destination_id)? {
        return Err(ExecutionError::DestinationNotApproved(format!(
            "{} is not approved for project {}",
            profile.destination_id, project_id
        ))
        .into());
    }

    // (6) local readiness: fresh, ready, controls, sign-in, account continuity.
    let readiness = load_readiness_in_tx(tx, &profile.profile_id)?
        .ok_or_else(|| ExecutionError::ReadinessUnknown("profile was never probed".into()))?;
    if readiness.adapter_kind != profile.adapter_kind.as_str()
        || !readiness_is_fresh(&readiness, now)
    {
        return Err(ExecutionError::ReadinessStale("readiness expired or drifted".into()).into());
    }
    let observation = &readiness.observation;
    if unqualified_cli_image_without_diagnostics(profile.adapter_kind, observation) {
        let control = observation
            .required_controls
            .first_unproven(profile.adapter_kind)
            .unwrap_or("qualified_build");
        return Err(ExecutionError::ControlUnverified(format!("{control} is not proven")).into());
    }
    if observation.capability_state != CapabilityState::Ready {
        return Err(ExecutionError::CapabilityUnavailable(format!(
            "adapter {} is {:?}",
            profile.adapter_kind.as_str(),
            observation.capability_state
        ))
        .into());
    }
    if let Some(control) = observation
        .required_controls
        .first_unproven(profile.adapter_kind)
    {
        return Err(ExecutionError::ControlUnverified(format!("{control} is not proven")).into());
    }
    match observation.sign_in_state {
        SignInState::NotSignedIn => {
            return Err(ExecutionError::NotSignedIn("sign-in or credential missing".into()).into())
        }
        SignInState::AuthUnknown => {
            return Err(ExecutionError::AuthStatusUnknown("sign-in status unknown".into()).into())
        }
        SignInState::SignedIn | SignInState::NotApplicable => {}
    }
    if let Some(connection_id) = &profile.connection_id {
        let connection = load_connection_in_tx(tx, connection_id)?
            .ok_or_else(|| ExecutionError::CapabilityUnavailable("connection missing".into()))?;
        if !connection.credential_configured {
            return Err(ExecutionError::NotSignedIn("credential missing".into()).into());
        }
    }
    if let Some(prior) = prior {
        check_account_continuity(&prior.account, &observation.account_identity)?;
    }

    Ok(readiness)
}

/// Validates admission steps 4-7 (profile, destination, readiness, budget) and binds the
/// attempt: inserts the pinned `run_executions` row and the usage reservation. Performs zero
/// process, network or per-run file effects.
pub(super) fn admit_selected_in_tx(
    tx: &rusqlite::Transaction<'_>,
    ctx: &AdmitContext<'_>,
    mode: AdmitMode<'_>,
) -> Result<(), AdmitFailure> {
    let (profile_id, pinned_revision, prior) = match &mode {
        AdmitMode::Submit(selection) => (
            selection.profile_id.clone(),
            selection.profile_revision,
            None,
        ),
        AdmitMode::Retry { prior_run_id } => {
            let prior = load_prior_execution_in_tx(tx, prior_run_id)?
                .ok_or_else(|| AdmitFailure::Internal("missing prior execution binding".into()))?;
            let pinned = prior.revision_pinned.then_some(prior.profile_revision);
            (prior.profile_id.clone(), pinned, Some(prior))
        }
    };

    // (4) profile existence, enabled, revision / material binding.
    let profile = load_profile_in_tx(tx, &profile_id, None)?
        .ok_or_else(|| ExecutionError::ProfileNotFound(profile_id.clone()))?;
    if !profile.enabled {
        return Err(ExecutionError::ProfileDisabled(profile_id).into());
    }
    if !crate::execution::openai::openai_profile_bounds_supported(
        profile.adapter_kind,
        &profile.bounds,
    ) {
        return Err(ExecutionError::CapabilityUnavailable(format!(
            "max_output_tokens below the OpenAI Responses minimum of {}",
            crate::execution::openai::MIN_OPENAI_MAX_OUTPUT_TOKENS
        ))
        .into());
    }
    if let Some(rev) = pinned_revision {
        if profile.profile_revision != rev {
            return Err(ExecutionError::ProfileRevisionMismatch(format!(
                "profile {profile_id} is at revision {}, pinned {rev}",
                profile.profile_revision
            ))
            .into());
        }
    }
    if let Some(prior) = &prior {
        if !prior.revision_pinned && profile.material_binding() != prior.binding {
            return Err(ExecutionError::ExecutionBindingChanged(
                "profile material binding changed since the prior attempt".into(),
            )
            .into());
        }
    }

    let readiness = check_destination_and_readiness_in_tx(
        tx,
        ctx.project_id,
        &profile,
        ctx.now,
        prior.as_ref(),
    )?;
    let observation = &readiness.observation;

    // (7) budget scope and optional profile sub-caps, serialized by the writer transaction.
    let scope = load_scope_in_tx(tx, &profile.budget_scope)?
        .ok_or_else(|| AdmitFailure::Internal("budget scope missing".into()))?;
    let meter = profile.adapter_kind.meter_unit();
    let reservation = estimate_reservation(
        meter,
        ctx.goal_chars,
        profile.bounds.max_output_tokens,
        observation.cost_rates.as_ref(),
    );
    let period = period_key(ctx.now);
    check_caps(
        "budget scope",
        ledger_in_tx(tx, &scope.budget_scope, &period, None)?,
        CapLimits {
            max_concurrency: Some(scope.max_concurrency),
            token_cap: scope.period_token_cap,
            cost_cap: scope.period_cost_micros_usd_cap,
            request_cap: scope.period_request_cap,
        },
        &reservation,
    )?;
    if let Some(sub) = &profile.bounds.sub_caps {
        check_caps(
            "profile",
            ledger_in_tx(tx, &scope.budget_scope, &period, Some(&profile_id))?,
            CapLimits {
                max_concurrency: sub.max_concurrency,
                token_cap: sub.period_token_cap,
                cost_cap: sub.period_cost_micros_usd_cap,
                request_cap: sub.period_request_cap,
            },
            &reservation,
        )?;
    }

    let now_str = rfc3339(ctx.now);
    let controls = controls_for_admission(profile.adapter_kind, &observation.required_controls);
    let controls_json = serde_json::to_string(&controls)
        .map_err(|e| AdmitFailure::Internal(format!("encode controls: {e}")))?;
    let account = &observation.account_identity;
    tx.execute(
        "INSERT INTO run_executions (
             run_id, profile_id, profile_revision, revision_pinned, adapter_kind, destination_id,
             connection_id, requested_model, tool_policy, budget_scope, account_status,
             account_fingerprint, readiness_fingerprint, controls_json, created_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
        params![
            ctx.run_id,
            &profile_id,
            profile.profile_revision,
            pinned_revision.is_some() as i64,
            profile.adapter_kind.as_str(),
            &profile.destination_id,
            &profile.connection_id,
            &profile.requested_model,
            &profile.tool_policy,
            &profile.budget_scope,
            if account.status == AccountStatus::Verified {
                "verified"
            } else {
                "unknown"
            },
            &account.fingerprint,
            &readiness.fingerprint,
            &controls_json,
            &now_str,
        ],
    )
    .map_err(|e| AdmitFailure::Internal(format!("insert run execution: {e}")))?;

    let reserved_json = serde_json::to_string(&reservation)
        .map_err(|e| AdmitFailure::Internal(format!("encode reservation: {e}")))?;
    tx.execute(
        "INSERT INTO exec_usage_reservations (
             reservation_id, run_id, budget_scope, profile_id, period_key, meter_unit, status,
             measurement_status, reserved_json, charge_tokens, charge_cost_micros,
             charge_requests, slot_held, created_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'reserved', 'not_applicable', ?7, ?8, ?9, ?10, 1, ?11)",
        params![
            Uuid::new_v4().to_string(),
            ctx.run_id,
            &scope.budget_scope,
            &profile_id,
            &period,
            meter.as_str(),
            &reserved_json,
            reservation.total_tokens.unwrap_or(0),
            reservation.cost_micros_usd.unwrap_or(0),
            reservation.requests.unwrap_or(0),
            &now_str,
        ],
    )
    .map_err(|e| AdmitFailure::Internal(format!("insert usage reservation: {e}")))?;
    Ok(())
}

fn parse_usage_amounts(raw: &str) -> Result<UsageAmounts, RunError> {
    serde_json::from_str(raw).map_err(|e| internal("decode usage amounts", e))
}

fn read_receipt_in_tx(
    tx: &rusqlite::Transaction<'_>,
    profile_str: &str,
    run_id_str: &str,
) -> Result<Option<ExecutionReceipt>, RunError> {
    #[allow(clippy::type_complexity)]
    let row: Option<(
        String,
        i64,
        String,
        String,
        String,
        Option<String>,
        Option<String>,
        String,
        String,
        Option<String>,
        String,
        Option<String>,
        Option<String>,
    )> = tx
        .query_row(
            "SELECT profile_id, profile_revision, adapter_kind, destination_id, budget_scope,
                    connection_id, requested_model, account_status, controls_json,
                    account_fingerprint, COALESCE(resolved_json, ''), provider_request_id,
                    tool_policy
             FROM run_executions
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
                    r.get(6)?,
                    r.get(7)?,
                    r.get(8)?,
                    r.get(9)?,
                    r.get(10)?,
                    r.get(11)?,
                    r.get(12)?,
                ))
            },
        )
        .optional()
        .map_err(|e| internal("load execution receipt", e))?;
    let Some((
        profile_id,
        profile_revision,
        adapter_raw,
        destination_id,
        budget_scope,
        connection_id,
        requested_model,
        account_status,
        controls_json,
        account_fingerprint,
        resolved_json,
        provider_request_id,
        _tool_policy,
    )) = row
    else {
        return Ok(None);
    };
    let adapter_kind = AdapterKind::parse(&adapter_raw)
        .ok_or_else(|| RunError::Internal("corrupt adapter_kind".into()))?;
    let controls: ReceiptControls =
        serde_json::from_str(&controls_json).map_err(|e| internal("decode controls", e))?;
    let resolved: ResolvedIdentity = if resolved_json.is_empty() {
        // Nothing observed yet: structural identity only, every evidence field unknown.
        ResolvedIdentity::from_evidence(adapter_kind, &destination_id, None, None, None, None)
    } else {
        serde_json::from_str(&resolved_json).map_err(|e| internal("decode resolved", e))?
    };
    let account_identity = AccountIdentity {
        status: if account_status == "verified" {
            AccountStatus::Verified
        } else {
            AccountStatus::Unknown
        },
        fingerprint: account_fingerprint,
    };

    #[allow(clippy::type_complexity)]
    let usage_row: (
        String,
        String,
        String,
        String,
        String,
        String,
        String,
        Option<String>,
    ) = tx
        .query_row(
            "SELECT reservation_id, budget_scope, meter_unit, status, measurement_status,
                    period_key, reserved_json, actual_json
             FROM exec_usage_reservations WHERE run_id = ?1",
            params![run_id_str],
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
                ))
            },
        )
        .map_err(|e| internal("load usage receipt", e))?;
    let usage = UsageReceipt {
        reservation_id: Uuid::parse_str(&usage_row.0)
            .map_err(|e| internal("decode reservation id", e))?,
        budget_scope: usage_row.1,
        meter_unit: MeterUnit::parse(&usage_row.2)
            .ok_or_else(|| RunError::Internal("corrupt meter_unit".into()))?,
        status: UsageStatus::parse(&usage_row.3)
            .ok_or_else(|| RunError::Internal("corrupt usage status".into()))?,
        measurement_status: MeasurementStatus::parse(&usage_row.4)
            .ok_or_else(|| RunError::Internal("corrupt measurement status".into()))?,
        period_key: usage_row.5,
        reserved: parse_usage_amounts(&usage_row.6)?,
        actual: usage_row
            .7
            .as_deref()
            .map(parse_usage_amounts)
            .transpose()?,
    };

    let mut stmt = tx
        .prepare(
            "SELECT source_id, ref_id, sha256 FROM run_evidence
             WHERE run_id = ?1 AND profile_id = ?2 AND kind = 'source_snapshot'
             ORDER BY COALESCE(source_order, 9999) ASC, ref_id ASC",
        )
        .map_err(|e| internal("prepare pinned inputs", e))?;
    let pinned_inputs = stmt
        .query_map(params![run_id_str, profile_str], |r| {
            Ok((
                r.get::<_, Option<String>>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })
        .map_err(|e| internal("query pinned inputs", e))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| internal("collect pinned inputs", e))?
        .into_iter()
        .map(|(source_id, ref_id, sha256)| {
            Ok(PinnedInput {
                source_id: source_id.unwrap_or_default(),
                ref_id: Uuid::parse_str(&ref_id).map_err(|e| internal("decode pinned ref", e))?,
                sha256,
            })
        })
        .collect::<Result<Vec<_>, RunError>>()?;

    Ok(Some(ExecutionReceipt {
        profile_id,
        profile_revision,
        budget_scope,
        account_identity,
        requested: RequestedIdentity {
            adapter_kind,
            destination_id,
            connection_id,
            model: requested_model,
        },
        resolved,
        pinned_inputs,
        controls,
        usage,
        provider_request_id: provider_request_id.filter(|s| !s.is_empty()),
    }))
}

/// Settles every reservation whose run is terminal, inside the committing transaction.
pub(super) fn sweep_terminal_usage(tx: &rusqlite::Transaction<'_>) -> Result<(), RunError> {
    #[allow(clippy::type_complexity)]
    let pending: Vec<(
        String,
        String,
        String,
        String,
        Option<String>,
        Option<String>,
        String,
        Option<String>,
    )> = {
        let mut stmt = tx
            .prepare(
                "SELECT r.reservation_id, r.run_id, r.meter_unit, r.reserved_json,
                        e.may_dispatch_at, e.dispatch_aborted_at, e.effect_state,
                        o.observation_json
                 FROM exec_usage_reservations r
                 JOIN runs ru ON ru.run_id = r.run_id
                 JOIN run_executions e ON e.run_id = r.run_id
                 LEFT JOIN exec_usage_observations o
                        ON o.run_id = r.run_id AND o.reservation_id = r.reservation_id
                 WHERE r.status = 'reserved'
                   AND ru.state IN ('succeeded', 'failed', 'cancelled', 'interrupted')",
            )
            .map_err(|e| internal("prepare usage sweep", e))?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                ))
            })
            .map_err(|e| internal("query usage sweep", e))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| internal("collect usage sweep", e))?
    };
    for (reservation_id, run_id, meter_raw, reserved_json, marker, aborted, effect, observation) in
        pending
    {
        let meter = MeterUnit::parse(&meter_raw)
            .ok_or_else(|| RunError::Internal("corrupt meter_unit".into()))?;
        let reserved = parse_usage_amounts(&reserved_json)?;
        let observation: Option<UsageObservation> = observation
            .as_deref()
            .map(serde_json::from_str)
            .transpose()
            .map_err(|e| internal("decode usage observation", e))?;
        let evidence = if marker.is_some() && aborted.is_none() {
            DispatchEvidence::Dispatched
        } else {
            DispatchEvidence::NeverDispatched
        };
        let settled = settle_usage(meter, &reserved, observation.as_ref(), evidence);
        let actual_json = settled
            .actual
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(|e| internal("encode actual usage", e))?;
        tx.execute(
            "UPDATE exec_usage_reservations
             SET status = ?1, measurement_status = ?2, actual_json = ?3, charge_tokens = ?4,
                 charge_cost_micros = ?5, charge_requests = ?6, slot_held = ?7, settled_at = ?8
             WHERE reservation_id = ?9 AND status = 'reserved'",
            params![
                settled.status.as_str(),
                settled.measurement.as_str(),
                actual_json,
                settled.charge.total_tokens.unwrap_or(0),
                settled.charge.cost_micros_usd.unwrap_or(0),
                settled.charge.requests.unwrap_or(0),
                (effect == "unresolved") as i64,
                rfc3339(Utc::now()),
                &reservation_id,
            ],
        )
        .map_err(|e| internal("settle usage reservation", e))?;
        let _ = run_id;
    }
    Ok(())
}

/// Per-run facts restart recovery needs before it classifies a run.
pub(super) struct RecoveryExecution {
    pub adapter_kind: AdapterKind,
    pub dispatched: bool,
}

pub(super) fn recovery_execution_in_tx(
    tx: &rusqlite::Transaction<'_>,
    run_id: &str,
) -> Result<Option<RecoveryExecution>, RunError> {
    let row: Option<(String, Option<String>, Option<String>)> = tx
        .query_row(
            "SELECT adapter_kind, may_dispatch_at, dispatch_aborted_at
             FROM run_executions WHERE run_id = ?1",
            params![run_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(|e| internal("load recovery execution", e))?;
    row.map(|(kind, marker, aborted)| {
        Ok(RecoveryExecution {
            adapter_kind: AdapterKind::parse(&kind)
                .ok_or_else(|| RunError::Internal("corrupt adapter_kind".into()))?,
            dispatched: marker.is_some() && aborted.is_none(),
        })
    })
    .transpose()
}

pub(super) fn set_effect_state_in_tx(
    tx: &rusqlite::Transaction<'_>,
    run_id: &str,
    state: &str,
) -> Result<(), RunError> {
    tx.execute(
        "UPDATE run_executions SET effect_state = ?1 WHERE run_id = ?2",
        params![state, run_id],
    )
    .map_err(|e| internal("update effect state", e))?;
    Ok(())
}

/// Resolves the effect state of one run being recovered. A `Running` post-marker attempt is
/// unresolved unless the adapter proves absence; cloud attempts have no local process, and a
/// `Verifying` attempt already finished its adapter work.
pub(super) fn classify_recovered_effect(
    exec: &RecoveryExecution,
    state: RunState,
    run_id: Uuid,
    probe: Option<&dyn EffectProbe>,
) -> bool {
    if !exec.dispatched || state != RunState::Running {
        return true;
    }
    if exec.adapter_kind.is_cloud() {
        return true;
    }
    probe.is_some_and(|p| p.confirm_absent(exec.adapter_kind, run_id))
}

/// Applies the unresolved-effect override to a recovery settlement (never over `Succeeded`).
pub(super) fn apply_unresolved_override(
    state: RunState,
    mut outcome: Outcome,
    unresolved: bool,
) -> (RunState, Outcome) {
    if !unresolved || state == RunState::Succeeded {
        return (state, outcome);
    }
    outcome.state = TerminalOutcomeState::Interrupted;
    outcome.reason = Some("service_restarted".into());
    outcome.report = None;
    outcome.reconciliation_required = true;
    (RunState::Interrupted, outcome)
}

/// Removes every per-run execution directory left by an interrupted attempt.
pub(super) fn cleanup_stale_run_dirs(data_root: &Path) {
    let tmp = data_root.join("tmp");
    let Ok(entries) = std::fs::read_dir(&tmp) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with("exec-") {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// The run's effect state. A reviewed report run has no `run_executions` row: an unresolved
/// step makes the run unresolved, and a resolved one, with none unresolved, resolved.
fn effect_state_in_tx(
    tx: &rusqlite::Transaction<'_>,
    run_id: &str,
) -> Result<Option<String>, RunError> {
    let single: Option<String> = tx
        .query_row(
            "SELECT effect_state FROM run_executions WHERE run_id = ?1",
            params![run_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| internal("load effect state", e))?;
    if single.is_some() {
        return Ok(single);
    }
    tx.query_row(
        "SELECT CASE WHEN SUM(effect_state = 'unresolved') > 0 THEN 'unresolved'
                     WHEN SUM(effect_state = 'resolved') > 0 THEN 'resolved' END
         FROM wf_steps WHERE run_id = ?1",
        params![run_id],
        |r| r.get(0),
    )
    .map_err(|e| internal("load step effect state", e))
}

/// True when a recovered effect on `run_id` was later positively proven absent.
pub(super) fn effect_cleared_in_tx(
    tx: &rusqlite::Transaction<'_>,
    run_id: &str,
) -> Result<bool, RunError> {
    Ok(effect_state_in_tx(tx, run_id)?.as_deref() == Some("resolved"))
}

/// True while a post-dispatch effect on `run_id` is held unresolved, however it was settled.
pub(super) fn effect_unresolved_in_tx(
    tx: &rusqlite::Transaction<'_>,
    run_id: &str,
) -> Result<bool, RunError> {
    Ok(effect_state_in_tx(tx, run_id)?.as_deref() == Some("unresolved"))
}

impl StateStore {
    fn exec_write<T>(
        &self,
        mut f: impl FnMut(&rusqlite::Transaction<'_>) -> Result<T, RunError>,
    ) -> Result<T, RunError> {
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
        let result = run_immediate_run_tx(conn, &self.inner.closed, |tx| f(tx))?;
        self.inner.event_notify.notify_waiters();
        Ok(result)
    }

    fn exec_read<T>(
        &self,
        mut f: impl FnMut(&rusqlite::Transaction<'_>) -> Result<T, RunError>,
    ) -> Result<T, RunError> {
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
        run_read_tx(conn, &self.inner.closed, |tx| f(tx))
    }

    // -----------------------------------------------------------------------------------------
    // Service-private provisioning (no wire contract in v1.1). Each call is one writer tx.
    // -----------------------------------------------------------------------------------------

    /// Creates or replaces a budget scope. The revision increments on every mutation.
    pub fn exec_put_budget_scope(
        &self,
        scope: &str,
        max_concurrency: i64,
        token_cap: Option<i64>,
        cost_cap: Option<i64>,
        request_cap: Option<i64>,
    ) -> Result<BudgetScopeRecord, RunError> {
        apollo_core::provisioning::validate_opaque_id("budget_scope", scope)
            .map_err(|e| RunError::InvalidRequest(e.to_string()))?;
        if !(1..=16).contains(&max_concurrency) {
            return Err(RunError::InvalidRequest(
                "max_concurrency must be in 1..=16".into(),
            ));
        }
        self.exec_write(|tx| {
            let revision = load_scope_in_tx(tx, scope)?.map_or(1, |s| s.revision + 1);
            tx.execute(
                "INSERT INTO exec_budget_scopes (
                     budget_scope, revision, max_concurrency, period_token_cap,
                     period_cost_micros_usd_cap, period_request_cap
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(budget_scope) DO UPDATE SET
                     revision = excluded.revision, max_concurrency = excluded.max_concurrency,
                     period_token_cap = excluded.period_token_cap,
                     period_cost_micros_usd_cap = excluded.period_cost_micros_usd_cap,
                     period_request_cap = excluded.period_request_cap",
                params![
                    scope,
                    revision,
                    max_concurrency,
                    token_cap,
                    cost_cap,
                    request_cap
                ],
            )
            .map_err(|e| internal("upsert budget scope", e))?;
            Ok(BudgetScopeRecord {
                budget_scope: scope.to_string(),
                revision,
                max_concurrency,
                period_token_cap: token_cap,
                period_cost_micros_usd_cap: cost_cap,
                period_request_cap: request_cap,
            })
        })
    }

    /// Declares a cloud connection: one vendor account that owns `budget_scope`.
    pub fn exec_put_connection(
        &self,
        connection_id: &str,
        destination_id: &str,
        budget_scope: &str,
        credential_configured: bool,
    ) -> Result<ConnectionRecord, RunError> {
        apollo_core::provisioning::validate_opaque_id("connection_id", connection_id)
            .map_err(|e| RunError::InvalidRequest(e.to_string()))?;
        if !apollo_core::execution::is_canonical_destination(destination_id) {
            return Err(RunError::InvalidRequest("unknown destination_id".into()));
        }
        self.exec_write(|tx| {
            if load_scope_in_tx(tx, budget_scope)?.is_none() {
                return Err(RunError::InvalidRequest("unknown budget scope".into()));
            }
            tx.execute(
                "INSERT INTO exec_connections (
                     connection_id, destination_id, budget_scope, credential_revision,
                     credential_configured, credential_binding_id
                 ) VALUES (?1, ?2, ?3, 1, ?4, ?5)
                 ON CONFLICT(connection_id) DO UPDATE SET
                     destination_id = excluded.destination_id,
                     budget_scope = excluded.budget_scope,
                     credential_configured = excluded.credential_configured",
                params![
                    connection_id,
                    destination_id,
                    budget_scope,
                    credential_configured as i64,
                    Uuid::new_v4().to_string()
                ],
            )
            .map_err(|e| internal("upsert connection", e))?;
            load_connection_in_tx(tx, connection_id)?
                .ok_or_else(|| RunError::Internal("connection vanished".into()))
        })
    }

    /// Rotates the private credential within the same connection: `credential_revision`
    /// increments while `connection_id` and `budget_scope` stay put.
    pub fn exec_rotate_credential(
        &self,
        connection_id: &str,
    ) -> Result<ConnectionRecord, RunError> {
        self.exec_write(|tx| {
            let updated = tx
                .execute(
                    "UPDATE exec_connections
                     SET credential_revision = credential_revision + 1,
                         credential_configured = 1, credential_binding_id = ?2
                     WHERE connection_id = ?1",
                    params![connection_id, Uuid::new_v4().to_string()],
                )
                .map_err(|e| internal("rotate credential", e))?;
            if updated == 0 {
                return Err(RunError::NotFound("connection not found".into()));
            }
            load_connection_in_tx(tx, connection_id)?
                .ok_or_else(|| RunError::Internal("connection vanished".into()))
        })
    }

    pub fn exec_set_credential_configured(
        &self,
        connection_id: &str,
        configured: bool,
    ) -> Result<(), RunError> {
        self.exec_write(|tx| {
            tx.execute(
                "UPDATE exec_connections SET credential_configured = ?2 WHERE connection_id = ?1",
                params![connection_id, configured as i64],
            )
            .map_err(|e| internal("set credential flag", e))?;
            Ok(())
        })
    }

    pub fn exec_get_connection(
        &self,
        connection_id: &str,
    ) -> Result<Option<ConnectionRecord>, RunError> {
        self.exec_read(|tx| load_connection_in_tx(tx, connection_id))
    }

    /// The connection's private credential binding. The binding ID never leaves the service.
    pub(crate) fn exec_credential_binding(
        &self,
        connection_id: &str,
    ) -> Result<Option<crate::credentials::CredentialBinding>, RunError> {
        self.exec_read(|tx| {
            tx.query_row(
                "SELECT credential_binding_id, credential_revision, credential_configured
                 FROM exec_connections WHERE connection_id = ?1",
                params![connection_id],
                |r| {
                    Ok(crate::credentials::CredentialBinding {
                        connection_id: connection_id.to_string(),
                        binding_id: r.get(0)?,
                        revision: r.get(1)?,
                        configured: r.get::<_, i64>(2)? != 0,
                    })
                },
            )
            .optional()
            .map_err(|e| internal("load credential binding", e))
        })
    }

    /// Points the connection at a newly stored credential blob: a fresh binding ID, the next
    /// `credential_revision` and `credential_configured`. Returns the previous binding ID.
    pub(crate) fn exec_bind_credential(
        &self,
        connection_id: &str,
        binding_id: &str,
    ) -> Result<(ConnectionRecord, String), RunError> {
        self.exec_write(|tx| {
            let previous: Option<String> = tx
                .query_row(
                    "SELECT credential_binding_id FROM exec_connections WHERE connection_id = ?1",
                    params![connection_id],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|e| internal("load credential binding", e))?;
            let Some(previous) = previous else {
                return Err(RunError::NotFound("connection not found".into()));
            };
            tx.execute(
                "UPDATE exec_connections
                 SET credential_revision = credential_revision + 1,
                     credential_configured = 1, credential_binding_id = ?2
                 WHERE connection_id = ?1",
                params![connection_id, binding_id],
            )
            .map_err(|e| internal("bind credential", e))?;
            let record = load_connection_in_tx(tx, connection_id)?
                .ok_or_else(|| RunError::Internal("connection vanished".into()))?;
            Ok((record, previous))
        })
    }

    /// Appends a new immutable profile revision (every mutation increments the revision).
    pub fn exec_put_profile(&self, input: &ProfileInput) -> Result<ProfileRecord, RunError> {
        apollo_core::provisioning::validate_opaque_id("profile_id", &input.profile_id)
            .map_err(|e| RunError::InvalidRequest(e.to_string()))?;
        let destination_id = input.adapter_kind.canonical_destination();
        if input.adapter_kind.is_cloud() != input.connection_id.is_some() {
            return Err(RunError::InvalidRequest(
                "cloud profiles require a connection_id; CLI profiles forbid one".into(),
            ));
        }
        if input.adapter_kind.is_cloud() && input.requested_model.is_none() {
            return Err(RunError::InvalidRequest(
                "cloud profiles require an explicit requested_model".into(),
            ));
        }
        if !(1000..=3_600_000).contains(&input.bounds.timeout_ms) {
            return Err(RunError::InvalidRequest(
                "timeout_ms must be in 1000..=3600000".into(),
            ));
        }
        validate_optional_bounds(&input.bounds)?;
        crate::execution::openai::validate_openai_profile_bounds(
            input.adapter_kind,
            &input.bounds,
        )?;
        self.exec_write(|tx| {
            let budget_scope = match &input.connection_id {
                Some(connection_id) => {
                    let connection = load_connection_in_tx(tx, connection_id)?
                        .ok_or_else(|| RunError::InvalidRequest("unknown connection".into()))?;
                    if connection.destination_id != destination_id {
                        return Err(RunError::InvalidRequest(
                            "connection destination does not match the adapter".into(),
                        ));
                    }
                    connection.budget_scope
                }
                None => {
                    let scope = input.budget_scope.clone().unwrap_or_else(|| {
                        input
                            .adapter_kind
                            .cli_budget_scope()
                            .unwrap_or("cli:default")
                            .to_string()
                    });
                    if load_scope_in_tx(tx, &scope)?.is_none() {
                        tx.execute(
                            "INSERT INTO exec_budget_scopes (budget_scope, revision, max_concurrency)
                             VALUES (?1, 1, 1)",
                            params![&scope],
                        )
                        .map_err(|e| internal("create default cli scope", e))?;
                    }
                    scope
                }
            };
            let previous = load_profile_in_tx(tx, &input.profile_id, None)?;
            let revision = previous.as_ref().map_or(1, |p| p.profile_revision + 1);
            // A readiness probe vouches for the adapter, connection and model it was taken
            // with: a change to any of them expires it, so admission needs a fresh probe.
            if previous.as_ref().is_some_and(|p| {
                p.adapter_kind != input.adapter_kind
                    || p.connection_id != input.connection_id
                    || p.requested_model != input.requested_model
            }) {
                tx.execute(
                    "UPDATE exec_readiness SET expires_at = checked_at WHERE profile_id = ?1",
                    params![&input.profile_id],
                )
                .map_err(|e| internal("expire readiness on profile change", e))?;
            }
            let bounds_json = serde_json::to_string(&input.bounds)
                .map_err(|e| internal("encode profile bounds", e))?;
            tx.execute(
                "INSERT INTO exec_profiles (
                     profile_id, profile_revision, display_name, role_label, adapter_kind,
                     destination_id, connection_id, requested_model, budget_scope, tool_policy,
                     bounds_json, enabled, created_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'disabled', ?10, ?11, ?12)",
                params![
                    &input.profile_id,
                    revision,
                    &input.display_name,
                    &input.role_label,
                    input.adapter_kind.as_str(),
                    destination_id,
                    &input.connection_id,
                    &input.requested_model,
                    &budget_scope,
                    &bounds_json,
                    input.enabled as i64,
                    rfc3339(Utc::now()),
                ],
            )
            .map_err(|e| internal("insert profile revision", e))?;
            load_profile_in_tx(tx, &input.profile_id, Some(revision))?
                .ok_or_else(|| RunError::Internal("profile vanished".into()))
        })
    }

    pub fn exec_get_profile(
        &self,
        profile_id: &str,
        revision: Option<i64>,
    ) -> Result<Option<ProfileRecord>, RunError> {
        self.exec_read(|tx| load_profile_in_tx(tx, profile_id, revision))
    }

    /// Approves or revokes `(project_id, destination_id)`. Revocation is one serialized writer
    /// transaction, so it linearizes against the `may_dispatch` commit.
    pub fn exec_set_destination_approval(
        &self,
        project_id: &str,
        destination_id: &str,
        approved: bool,
        note: Option<&str>,
    ) -> Result<DestinationApprovalRecord, RunError> {
        if !apollo_core::execution::is_canonical_destination(destination_id) {
            return Err(RunError::InvalidRequest("unknown destination_id".into()));
        }
        let now = rfc3339(self.inner.clock.now());
        self.exec_write(|tx| {
            tx.execute(
                "INSERT INTO exec_destination_approvals (
                     project_id, destination_id, approved, approved_revision, updated_at,
                     data_controls_note
                 ) VALUES (?1, ?2, ?3, 1, ?4, ?5)
                 ON CONFLICT(project_id, destination_id) DO UPDATE SET
                     approved = excluded.approved,
                     approved_revision = approved_revision + 1,
                     updated_at = excluded.updated_at,
                     data_controls_note = excluded.data_controls_note",
                params![project_id, destination_id, approved as i64, &now, note],
            )
            .map_err(|e| internal("upsert destination approval", e))?;
            let revision: i64 = tx
                .query_row(
                    "SELECT approved_revision FROM exec_destination_approvals
                     WHERE project_id = ?1 AND destination_id = ?2",
                    params![project_id, destination_id],
                    |r| r.get(0),
                )
                .map_err(|e| internal("read approval revision", e))?;
            Ok(DestinationApprovalRecord {
                project_id: project_id.to_string(),
                destination_id: destination_id.to_string(),
                approved,
                approved_revision: revision,
                updated_at: now.clone(),
                data_controls_note: note.map(str::to_string),
            })
        })
    }

    /// Persists the result of an explicit local probe for the profile's current revision.
    pub fn exec_record_probe(
        &self,
        profile_id: &str,
        observation: &ProbeObservation,
    ) -> Result<ProfileStatus, RunError> {
        let now = self.inner.clock.now();
        self.exec_write(|tx| {
            let profile = load_profile_in_tx(tx, profile_id, None)?.ok_or_else(|| {
                RunError::Execution(ExecutionError::ProfileNotFound(profile_id.into()))
            })?;
            if !observation.account_identity.is_well_formed() {
                return Err(RunError::InvalidRequest(
                    "malformed account identity".into(),
                ));
            }
            let json =
                serde_json::to_string(observation).map_err(|e| internal("encode readiness", e))?;
            tx.execute(
                "INSERT INTO exec_readiness (
                     profile_id, adapter_kind, observation_json, fingerprint, checked_at, expires_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(profile_id) DO UPDATE SET
                     adapter_kind = excluded.adapter_kind,
                     observation_json = excluded.observation_json,
                     fingerprint = excluded.fingerprint,
                     checked_at = excluded.checked_at, expires_at = excluded.expires_at",
                params![
                    profile_id,
                    profile.adapter_kind.as_str(),
                    &json,
                    observation.fingerprint(),
                    rfc3339(now),
                    rfc3339(now + chrono::Duration::seconds(READINESS_TTL_SECS)),
                ],
            )
            .map_err(|e| internal("upsert readiness", e))?;
            profile_status_in_tx(tx, &profile, now)
        })
    }

    /// Expires every readiness record of `adapter_kind` after a post-run boundary observation
    /// changed (contract §4.3.2): later admissions return `readiness_stale` until an explicit
    /// probe.
    pub fn exec_invalidate_readiness(&self, adapter_kind: AdapterKind) -> Result<usize, RunError> {
        self.exec_write(|tx| {
            tx.execute(
                "UPDATE exec_readiness SET expires_at = checked_at WHERE adapter_kind = ?1",
                params![adapter_kind.as_str()],
            )
            .map_err(|e| internal("invalidate readiness", e))
        })
    }

    /// Reports readiness freshness for the profile's current revision (no probing).
    pub fn exec_profile_status(&self, profile_id: &str) -> Result<ProfileStatus, RunError> {
        let now = self.inner.clock.now();
        self.exec_read(|tx| {
            let profile = load_profile_in_tx(tx, profile_id, None)?.ok_or_else(|| {
                RunError::Execution(ExecutionError::ProfileNotFound(profile_id.into()))
            })?;
            profile_status_in_tx(tx, &profile, now)
        })
    }

    /// The active revision of each profile with its readiness freshness, ordered by
    /// `profile_id`, at most `limit`, in one read transaction (contract 1.3a). Never probes.
    pub fn exec_list_profiles(&self, limit: usize) -> Result<Vec<ListedProfile>, RunError> {
        let now = self.inner.clock.now();
        self.exec_read(|tx| {
            let ids: Vec<String> = {
                let mut stmt = tx
                    .prepare(
                        "SELECT DISTINCT profile_id FROM exec_profiles
                         ORDER BY profile_id LIMIT ?1",
                    )
                    .map_err(|e| internal("list execution profiles", e))?;
                let rows = stmt
                    .query_map(params![limit as i64], |r| r.get(0))
                    .map_err(|e| internal("list execution profiles", e))?;
                rows.collect::<Result<_, _>>()
                    .map_err(|e| internal("list execution profiles", e))?
            };
            let mut items = Vec::with_capacity(ids.len());
            for id in ids {
                let Some(profile) = load_profile_in_tx(tx, &id, None)? else {
                    continue;
                };
                let readiness = profile_status_in_tx(tx, &profile, now)?.readiness_state;
                // The code admission would return for the stored observation (1.3a).
                let blocked = load_readiness_in_tx(tx, &id)?
                    .filter(|row| row.adapter_kind == profile.adapter_kind.as_str())
                    .and_then(|row| observation_blocker(profile.adapter_kind, &row.observation));
                items.push((profile, readiness, blocked));
            }
            Ok(items)
        })
    }

    /// Reads a run snapshot and its execution receipt in one SQLite read transaction.
    pub fn get_run_snapshot_with_execution(
        &self,
        caller: apollo_core::admission::CallerContext,
        run_id: Uuid,
    ) -> Result<(Snapshot, Option<ExecutionReceipt>), RunError> {
        apollo_core::admission::check_caller_history_access(&caller, self.inner.profile_id)?;
        let profile_str = self.inner.profile_id.to_string();
        let run_id_str = run_id.to_string();
        self.exec_read(|tx| {
            let mut snapshot = read_snapshot_in_tx(tx, &profile_str, &run_id_str)?;
            let receipt = read_receipt_in_tx(tx, &profile_str, &run_id_str)?;
            if let Some(run) = workflow::projection_in_tx(tx, &run_id_str)? {
                let value =
                    serde_json::to_value(run).map_err(|e| internal("encode workflow", e))?;
                snapshot.extra.insert("workflow".into(), value);
            }
            Ok((snapshot, receipt))
        })
    }

    pub fn exec_receipt(&self, run_id: Uuid) -> Result<Option<ExecutionReceipt>, RunError> {
        let profile_str = self.inner.profile_id.to_string();
        let run_id_str = run_id.to_string();
        self.exec_read(|tx| read_receipt_in_tx(tx, &profile_str, &run_id_str))
    }

    /// Current charged ledger plus held concurrency slots for a scope and period.
    pub fn exec_ledger(&self, scope: &str, period: &str) -> Result<LedgerSnapshot, RunError> {
        self.exec_read(|tx| {
            let totals = ledger_in_tx(tx, scope, period, None)?;
            Ok(LedgerSnapshot {
                tokens: totals.tokens,
                cost_micros_usd: totals.cost_micros_usd,
                requests: totals.requests,
                active_slots: totals.active_slots,
            })
        })
    }

    pub fn exec_usage_audit_count(&self, run_id: Uuid) -> Result<i64, RunError> {
        let run_id_str = run_id.to_string();
        self.exec_read(|tx| {
            tx.query_row(
                "SELECT COUNT(*) FROM exec_usage_audit WHERE run_id = ?1",
                params![&run_id_str],
                |r| r.get(0),
            )
            .map_err(|e| internal("count usage audit", e))
        })
    }

    /// Dispatch facts for a selected run, or `None` for a deterministic run.
    pub fn exec_dispatch_info(&self, run_id: Uuid) -> Result<Option<ExecDispatchInfo>, RunError> {
        let run_id_str = run_id.to_string();
        self.exec_read(|tx| {
            let row: Option<(String, i64, Option<String>, String)> = tx
                .query_row(
                    "SELECT profile_id, profile_revision, may_dispatch_at, readiness_fingerprint
                     FROM run_executions WHERE run_id = ?1",
                    params![&run_id_str],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()
                .map_err(|e| internal("load dispatch info", e))?;
            let Some((profile_id, revision, marker, readiness_fingerprint)) = row else {
                return Ok(None);
            };
            let profile = load_profile_in_tx(tx, &profile_id, Some(revision))?
                .ok_or_else(|| RunError::Internal("pinned profile revision missing".into()))?;
            Ok(Some(ExecDispatchInfo {
                profile,
                dispatched: marker.is_some(),
                readiness_fingerprint,
            }))
        })
    }

    /// Reads the live authority (Stop, grants, destination approval) for a selected run.
    pub fn authority_loss(&self, run_id: Uuid) -> Option<AuthorityLoss> {
        if self.inner.closed.load(Ordering::SeqCst) {
            return Some(AuthorityLoss::Stop);
        }
        let profile_str = self.inner.profile_id.to_string();
        let run_id_str = run_id.to_string();
        self.exec_read(|tx| authority_loss_in_tx(tx, &profile_str, &run_id_str))
            .unwrap_or(Some(AuthorityLoss::Stop))
    }

    /// The pre-dispatch linearization point. Authority re-reads and the durable `may_dispatch`
    /// marker commit in ONE SQLite writer transaction: exactly one of "authorize" or "deny and
    /// settle with the reservation released" is committed.
    pub fn commit_may_dispatch(
        &self,
        run_id: Uuid,
        inside_tx: &dyn Fn(),
    ) -> Result<DispatchDecision, RunError> {
        let profile_str = self.inner.profile_id.to_string();
        let run_id_str = run_id.to_string();
        let now = self.inner.clock.now();
        let now_str = rfc3339(now);
        self.exec_write(|tx| {
            let current = read_snapshot_in_tx(tx, &profile_str, &run_id_str)?;
            if current.state.is_terminal() {
                return Ok(DispatchDecision::Denied {
                    state: current.state,
                    reason: "already_terminal",
                });
            }
            let row: (String, i64, Option<String>, String, String) = tx
                .query_row(
                    "SELECT profile_id, profile_revision, may_dispatch_at, readiness_fingerprint,
                            account_status
                     FROM run_executions WHERE run_id = ?1",
                    params![&run_id_str],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )
                .map_err(|e| internal("load run execution", e))?;
            let (profile_id, pinned_revision, marker, readiness_fp, _account_status) = row;
            if marker.is_some() {
                return Err(RunError::InvalidRequest(
                    "may_dispatch already committed; automatic redispatch is forbidden".into(),
                ));
            }
            let project_id: String = tx
                .query_row(
                    "SELECT t.project_id FROM tasks t JOIN runs r ON r.task_id = t.task_id
                     WHERE r.run_id = ?1",
                    params![&run_id_str],
                    |r| r.get(0),
                )
                .map_err(|e| internal("load run project", e))?;
            let pinned = load_profile_in_tx(tx, &profile_id, Some(pinned_revision))?
                .ok_or_else(|| RunError::Internal("pinned profile revision missing".into()))?;

            // Authority re-reads, strictly ordered. The first failure wins.
            let denial: Option<(RunState, &'static str)> = (|| -> Result<_, RunError> {
                if current.cancel_requested {
                    return Ok(Some((RunState::Cancelled, "stop_requested")));
                }
                if !check_run_grants_active_in_tx(tx, &profile_str, &current.task_id, &run_id_str)?
                {
                    return Ok(Some((RunState::Failed, "grant_revoked")));
                }
                if !destination_approved_in_tx(tx, &project_id, &pinned.destination_id)? {
                    return Ok(Some((RunState::Failed, "destination_not_approved")));
                }
                let live = load_profile_in_tx(tx, &profile_id, None)?
                    .ok_or_else(|| RunError::Internal("profile vanished".into()))?;
                if !live.enabled {
                    return Ok(Some((RunState::Failed, "profile_disabled")));
                }
                if live.material_binding() != pinned.material_binding() {
                    return Ok(Some((RunState::Failed, "execution_binding_changed")));
                }
                if !crate::execution::openai::openai_profile_bounds_supported(
                    pinned.adapter_kind,
                    &pinned.bounds,
                ) {
                    return Ok(Some((RunState::Failed, "capability_unavailable")));
                }
                let readiness = load_readiness_in_tx(tx, &profile_id)?;
                let Some(readiness) = readiness else {
                    return Ok(Some((RunState::Failed, "readiness_stale")));
                };
                if readiness.adapter_kind != pinned.adapter_kind.as_str()
                    || !readiness_is_fresh(&readiness, now)
                    || readiness.fingerprint != readiness_fp
                {
                    return Ok(Some((RunState::Failed, "readiness_stale")));
                }
                if let Some(code) = observation_blocker(pinned.adapter_kind, &readiness.observation)
                {
                    return Ok(Some((RunState::Failed, code)));
                }
                if let Some(connection_id) = &pinned.connection_id {
                    match load_connection_in_tx(tx, connection_id)? {
                        Some(c) if c.credential_configured => {}
                        _ => return Ok(Some((RunState::Failed, "not_signed_in"))),
                    }
                }
                let prior = load_prior_execution_in_tx(tx, &run_id_str)?
                    .ok_or_else(|| RunError::Internal("run execution vanished".into()))?;
                if check_account_continuity(&prior.account, &readiness.observation.account_identity)
                    .is_err()
                {
                    return Ok(Some((RunState::Failed, "execution_binding_changed")));
                }
                Ok(None)
            })()?;

            inside_tx();

            if let Some((state, reason)) = denial {
                settle_in_tx(
                    tx,
                    &profile_str,
                    &run_id_str,
                    &current,
                    state,
                    reason,
                    &now_str,
                )?;
                return Ok(DispatchDecision::Denied { state, reason });
            }
            tx.execute(
                "UPDATE run_executions SET may_dispatch_at = ?1, effect_state = 'dispatched'
                 WHERE run_id = ?2",
                params![&now_str, &run_id_str],
            )
            .map_err(|e| internal("write may_dispatch marker", e))?;
            let pinned_adapter_version = load_readiness_in_tx(tx, &profile_id)?
                .and_then(|readiness| readiness.observation.adapter_version);
            Ok(DispatchDecision::Authorized {
                profile: pinned.clone(),
                pinned_adapter_version,
            })
        })
    }

    /// Optional refinement: the worker positively observed that no external effect started.
    pub fn abort_dispatch(&self, run_id: Uuid) -> Result<(), RunError> {
        let run_id_str = run_id.to_string();
        let now_str = rfc3339(self.inner.clock.now());
        self.exec_write(|tx| {
            tx.execute(
                "UPDATE run_executions SET dispatch_aborted_at = ?1
                 WHERE run_id = ?2 AND may_dispatch_at IS NOT NULL
                   AND dispatch_aborted_at IS NULL",
                params![&now_str, &run_id_str],
            )
            .map_err(|e| internal("commit dispatch_aborted", e))?;
            Ok(())
        })
    }

    /// Records one adapter usage observation keyed by `(run_id, reservation_id)`.
    pub fn record_usage_observation(
        &self,
        run_id: Uuid,
        observation: &UsageObservation,
    ) -> Result<ObservationOutcome, RunError> {
        let run_id_str = run_id.to_string();
        let now_str = rfc3339(self.inner.clock.now());
        let json = serde_json::to_string(observation)
            .map_err(|e| internal("encode usage observation", e))?;
        self.exec_write(|tx| {
            let (reservation_id, status): (String, String) = tx
                .query_row(
                    "SELECT reservation_id, status FROM exec_usage_reservations WHERE run_id = ?1",
                    params![&run_id_str],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .map_err(|e| internal("load reservation for observation", e))?;
            let existing: Option<String> = tx
                .query_row(
                    "SELECT observation_json FROM exec_usage_observations
                     WHERE run_id = ?1 AND reservation_id = ?2",
                    params![&run_id_str, &reservation_id],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|e| internal("load existing observation", e))?;
            let audit = |kind: &str| -> Result<ObservationOutcome, RunError> {
                tx.execute(
                    "INSERT INTO exec_usage_audit (run_id, reservation_id, kind, observation_json, recorded_at)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![&run_id_str, &reservation_id, kind, &json, &now_str],
                )
                .map_err(|e| internal("append usage audit", e))?;
                Ok(ObservationOutcome::Audited)
            };
            match existing {
                Some(prev) if prev == json => Ok(ObservationOutcome::Duplicate),
                Some(_) => audit("conflicting"),
                None if status != "reserved" => audit("late"),
                None => {
                    tx.execute(
                        "INSERT INTO exec_usage_observations (run_id, reservation_id, observation_json, observed_at)
                         VALUES (?1, ?2, ?3, ?4)",
                        params![&run_id_str, &reservation_id, &json, &now_str],
                    )
                    .map_err(|e| internal("insert usage observation", e))?;
                    Ok(ObservationOutcome::Recorded)
                }
            }
        })
    }

    /// Stores adapter-reported identity and observed controls on the attempt's receipt.
    pub fn record_resolved_execution(
        &self,
        run_id: Uuid,
        resolved: &ResolvedIdentity,
        provider_request_id: Option<&str>,
        working_dir_isolated: ControlVerification,
        env_minimized: ControlVerification,
    ) -> Result<(), RunError> {
        let run_id_str = run_id.to_string();
        let resolved_json =
            serde_json::to_string(resolved).map_err(|e| internal("encode resolved", e))?;
        self.exec_write(|tx| {
            let controls_json: String = tx
                .query_row(
                    "SELECT controls_json FROM run_executions WHERE run_id = ?1",
                    params![&run_id_str],
                    |r| r.get(0),
                )
                .map_err(|e| internal("load controls", e))?;
            let mut controls: ReceiptControls =
                serde_json::from_str(&controls_json).map_err(|e| internal("decode controls", e))?;
            controls.working_dir_isolated = working_dir_isolated;
            controls.env_minimized = env_minimized;
            tx.execute(
                "UPDATE run_executions
                 SET resolved_json = ?1, provider_request_id = ?2, controls_json = ?3
                 WHERE run_id = ?4",
                params![
                    &resolved_json,
                    provider_request_id,
                    serde_json::to_string(&controls).map_err(|e| internal("encode controls", e))?,
                    &run_id_str
                ],
            )
            .map_err(|e| internal("store resolved execution", e))?;
            Ok(())
        })
    }

    /// Live teardown could not prove process absence after `may_dispatch`: the run settles
    /// `interrupted` with `reconciliation_required`, the effect stays unresolved and the
    /// committed sweep keeps its concurrency slot until `exec_resolve_effect`.
    pub fn exec_settle_effect_unresolved(&self, run_id: Uuid) -> Result<(), RunError> {
        let profile_str = self.inner.profile_id.to_string();
        let run_id_str = run_id.to_string();
        let now_str = rfc3339(self.inner.clock.now());
        self.exec_write(|tx| {
            set_effect_state_in_tx(tx, &run_id_str, "unresolved")?;
            let current = read_snapshot_in_tx(tx, &profile_str, &run_id_str)?;
            if current.state.is_terminal() {
                tx.execute(
                    "UPDATE exec_usage_reservations SET slot_held = 1 WHERE run_id = ?1",
                    params![&run_id_str],
                )
                .map_err(|e| internal("hold unresolved slot", e))?;
                return Ok(());
            }
            let outcome = Outcome {
                state: TerminalOutcomeState::Interrupted,
                reason: Some("reconciliation_required".to_string()),
                checks: Vec::new(),
                report: None,
                evidence: super::read_run_evidence_refs_in_tx(tx, &profile_str, &run_id_str)?,
                reconciliation_required: true,
                extra: Default::default(),
            };
            settle_outcome_in_tx(
                tx,
                &profile_str,
                &run_id_str,
                &current,
                RunState::Interrupted,
                &outcome,
                &now_str,
            )
        })
    }

    /// Later recovery proof that a previously unresolved effect no longer exists: frees the
    /// held concurrency slot and unblocks explicit retry.
    pub fn exec_resolve_effect(&self, run_id: Uuid) -> Result<(), RunError> {
        let run_id_str = run_id.to_string();
        self.exec_write(|tx| {
            set_effect_state_in_tx(tx, &run_id_str, "resolved")?;
            tx.execute(
                "UPDATE exec_usage_reservations SET slot_held = 0 WHERE run_id = ?1",
                params![&run_id_str],
            )
            .map_err(|e| internal("release held slot", e))?;
            tx.execute(
                "UPDATE wf_steps SET effect_state = 'resolved', slot_held = 0
                 WHERE run_id = ?1 AND effect_state = 'unresolved'",
                params![&run_id_str],
            )
            .map_err(|e| internal("release held step slot", e))?;
            Ok(())
        })
    }

    /// Releases held unresolved effects that the owning adapter now positively proves absent.
    /// `task_of` limits the scan to that run's task. Returns how many were released.
    pub fn exec_reconcile_unresolved(
        &self,
        probe: &dyn EffectProbe,
        task_of: Option<Uuid>,
    ) -> Result<usize, RunError> {
        let profile_str = self.inner.profile_id.to_string();
        let task_of = task_of.map(|run_id| run_id.to_string());
        let held: Vec<(String, String)> = self.exec_read(|tx| {
            let mut stmt = tx
                .prepare(
                    "SELECT e.run_id, e.adapter_kind
                     FROM (SELECT run_id, adapter_kind, effect_state FROM run_executions
                           UNION ALL
                           SELECT run_id, adapter_kind, effect_state FROM wf_steps) e
                     JOIN runs r ON r.run_id = e.run_id
                     WHERE e.effect_state = 'unresolved' AND r.profile_id = ?1
                       AND (?2 IS NULL
                            OR r.task_id = (SELECT task_id FROM runs WHERE run_id = ?2))",
                )
                .map_err(|e| internal("prepare unresolved effects", e))?;
            let rows = stmt
                .query_map(params![&profile_str, &task_of], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })
                .map_err(|e| internal("query unresolved effects", e))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| internal("collect unresolved effects", e))?;
            Ok(rows)
        })?;
        // A run is released only when every unresolved effect it holds is proven absent.
        let mut runs: Vec<(String, Vec<String>)> = Vec::new();
        for (run_id, kind) in held {
            match runs.iter_mut().find(|(id, _)| *id == run_id) {
                Some((_, kinds)) => kinds.push(kind),
                None => runs.push((run_id, vec![kind])),
            }
        }
        let mut released = 0;
        for (run_id, kinds) in runs {
            let Ok(run_id) = Uuid::parse_str(&run_id) else {
                continue;
            };
            let proven = kinds.iter().all(|kind| {
                AdapterKind::parse(kind).is_some_and(|k| probe.confirm_unresolved_absent(k, run_id))
            });
            if proven {
                self.exec_resolve_effect(run_id)?;
                released += 1;
            }
        }
        Ok(released)
    }
}

fn authority_loss_in_tx(
    tx: &rusqlite::Transaction<'_>,
    profile_str: &str,
    run_id_str: &str,
) -> Result<Option<AuthorityLoss>, RunError> {
    let current = read_snapshot_in_tx(tx, profile_str, run_id_str)?;
    if current.cancel_requested {
        return Ok(Some(AuthorityLoss::Stop));
    }
    if !check_run_grants_active_in_tx(tx, profile_str, &current.task_id, run_id_str)? {
        return Ok(Some(AuthorityLoss::GrantRevoked));
    }
    let row: Option<(String, String)> = tx
        .query_row(
            "SELECT t.project_id, e.destination_id FROM run_executions e
             JOIN runs r ON r.run_id = e.run_id JOIN tasks t ON t.task_id = r.task_id
             WHERE e.run_id = ?1",
            params![run_id_str],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|e| internal("load run destination", e))?;
    if let Some((project_id, destination_id)) = row {
        if !destination_approved_in_tx(tx, &project_id, &destination_id)? {
            return Ok(Some(AuthorityLoss::DestinationNotApproved));
        }
    }
    Ok(None)
}

/// Settles a `verifying` run atomically: Stop and grant/destination revocation beat a post-run
/// boundary failure in a single writer transaction.
pub(super) fn settle_verifying_cutoff_in_tx(
    tx: &rusqlite::Transaction<'_>,
    profile_str: &str,
    run_id_str: &str,
    boundary_failed: bool,
    boundary_checks: Vec<apollo_core::wire::Check>,
    now_str: &str,
) -> Result<(Snapshot, bool), RunError> {
    let current = read_snapshot_in_tx(tx, profile_str, run_id_str)?;
    if current.state.is_terminal() {
        return Ok((current, false));
    }
    if current.state != RunState::Verifying {
        return Ok((current, false));
    }
    let evidence = super::read_run_evidence_refs_in_tx(tx, profile_str, run_id_str)?;
    let settle = |target_state: RunState, reason: &str, checks: Vec<apollo_core::wire::Check>| {
        let outcome = Outcome {
            state: if target_state == RunState::Cancelled {
                TerminalOutcomeState::Cancelled
            } else {
                TerminalOutcomeState::Failed
            },
            reason: Some(reason.to_string()),
            checks,
            report: None,
            evidence: evidence.clone(),
            reconciliation_required: false,
            extra: Default::default(),
        };
        settle_outcome_in_tx(
            tx,
            profile_str,
            run_id_str,
            &current,
            target_state,
            &outcome,
            now_str,
        )?;
        read_snapshot_in_tx(tx, profile_str, run_id_str).map(|snap| (snap, true))
    };

    if let Some(loss) = authority_loss_in_tx(tx, profile_str, run_id_str)? {
        let (target_state, reason) = loss.terminal();
        return settle(target_state, reason, Vec::new());
    }
    if boundary_failed {
        return settle(RunState::Failed, "check_failed", boundary_checks);
    }
    Ok((current, false))
}

/// Settles a non-terminal run as `failed` or `cancelled` inside an open writer transaction.
pub(super) fn settle_in_tx(
    tx: &rusqlite::Transaction<'_>,
    profile_str: &str,
    run_id_str: &str,
    current: &Snapshot,
    target_state: RunState,
    reason: &str,
    now_str: &str,
) -> Result<(), RunError> {
    let evidence = super::read_run_evidence_refs_in_tx(tx, profile_str, run_id_str)?;
    let outcome = Outcome {
        state: if target_state == RunState::Cancelled {
            TerminalOutcomeState::Cancelled
        } else {
            TerminalOutcomeState::Failed
        },
        reason: Some(reason.to_string()),
        checks: Vec::new(),
        report: None,
        evidence,
        reconciliation_required: false,
        extra: Default::default(),
    };
    settle_outcome_in_tx(
        tx,
        profile_str,
        run_id_str,
        current,
        target_state,
        &outcome,
        now_str,
    )
}

/// Writes a terminal outcome and its `settled` event for a non-terminal run.
fn settle_outcome_in_tx(
    tx: &rusqlite::Transaction<'_>,
    profile_str: &str,
    run_id_str: &str,
    current: &Snapshot,
    target_state: RunState,
    outcome: &Outcome,
    now_str: &str,
) -> Result<(), RunError> {
    use apollo_core::runs::{build_event, EventKind};
    let outcome_json =
        serde_json::to_string(outcome).map_err(|e| internal("encode terminal outcome", e))?;
    let next_seq = current.cursor_seq + 1;
    let run_uuid = Uuid::parse_str(run_id_str).map_err(|e| internal("decode run id", e))?;
    let event = build_event(
        run_uuid,
        next_seq,
        EventKind::Settled,
        target_state,
        now_str.to_string(),
    );
    tx.execute(
        "UPDATE runs SET state = ?1, cursor_seq = ?2, decision_json = NULL,
                outcome_json = ?3, updated_at = ?4
         WHERE run_id = ?5 AND profile_id = ?6",
        params![
            target_state.as_str(),
            next_seq,
            &outcome_json,
            now_str,
            run_id_str,
            profile_str
        ],
    )
    .map_err(|e| internal("update settled run", e))?;
    tx.execute(
        "INSERT INTO run_events (run_id, seq, event_type, state, occurred_at, payload_json)
         VALUES (?1, ?2, ?3, ?4, ?5, '{}')",
        params![
            run_id_str,
            event.seq,
            &event.event_type,
            event.state.as_str(),
            &event.occurred_at
        ],
    )
    .map_err(|e| internal("insert settled event", e))?;
    Ok(())
}

fn profile_status_in_tx(
    tx: &rusqlite::Transaction<'_>,
    profile: &ProfileRecord,
    now: DateTime<Utc>,
) -> Result<ProfileStatus, RunError> {
    let credential_configured = match &profile.connection_id {
        Some(id) => load_connection_in_tx(tx, id)?.is_some_and(|c| c.credential_configured),
        None => false,
    };
    let readiness = load_readiness_in_tx(tx, &profile.profile_id)?;
    let unknown_controls = RequiredControls {
        non_interactive: ControlVerification::Unverified,
        structured_output: ControlVerification::Unverified,
        tool_disable_verified: ControlVerification::Unverified,
        skill_disable_verified: ControlVerification::Unverified,
        process_tree_kill_verified: ControlVerification::Unverified,
        sign_in_probe_readonly: ControlVerification::Unverified,
    };
    Ok(match readiness {
        None => ProfileStatus {
            profile_id: profile.profile_id.clone(),
            profile_revision: profile.profile_revision,
            adapter_kind: profile.adapter_kind,
            adapter_version: None,
            destination_id: profile.destination_id.clone(),
            readiness_state: ReadinessState::Unknown,
            checked_at: None,
            expires_at: None,
            account_identity: AccountIdentity::unknown(),
            capability_state: CapabilityState::CapabilityUnknown,
            sign_in_state: SignInState::AuthUnknown,
            credential_configured,
            required_controls: unknown_controls,
            unknown_fields: vec!["readiness".to_string()],
        },
        Some(row) => {
            let fresh =
                readiness_is_fresh(&row, now) && row.adapter_kind == profile.adapter_kind.as_str();
            ProfileStatus {
                profile_id: profile.profile_id.clone(),
                profile_revision: profile.profile_revision,
                adapter_kind: profile.adapter_kind,
                adapter_version: row.observation.adapter_version.clone(),
                destination_id: profile.destination_id.clone(),
                readiness_state: if fresh {
                    ReadinessState::Fresh
                } else {
                    ReadinessState::Stale
                },
                checked_at: Some(row.checked_at.clone()),
                expires_at: Some(row.expires_at.clone()),
                account_identity: row.observation.account_identity.clone(),
                capability_state: row.observation.capability_state,
                sign_in_state: row.observation.sign_in_state,
                credential_configured,
                required_controls: row.observation.required_controls,
                unknown_fields: row.observation.unknown_fields.clone(),
            }
        }
    })
}

/// Receipt read for callers outside this module that already hold a transaction.
pub(crate) fn read_receipt_for_run(
    tx: &rusqlite::Transaction<'_>,
    profile_id: &str,
    run_id: &str,
) -> Result<Option<ExecutionReceipt>, RunError> {
    read_receipt_in_tx(tx, profile_id, run_id)
}
