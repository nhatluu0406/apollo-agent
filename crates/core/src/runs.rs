use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::admission::AdmissionError;
use crate::execution::ExecutionError;
use crate::wire::{
    ArtifactRef, Check, DecisionPrompt, Event, EvidenceRef, Outcome, RunState, Snapshot,
    TerminalOutcomeState,
};

pub const MAX_CURSOR: i64 = 9_007_199_254_740_991;
pub const SEMANTIC_RETRY_PAYLOAD_VERSION: i64 = 1;

#[derive(Debug, Clone, PartialEq, Error)]
pub enum RunError {
    #[error("invalid request: {0}")]
    InvalidRequest(String),
    #[error("invalid cursor: {0}")]
    InvalidCursor(String),
    #[error("cursor expired")]
    CursorExpired {
        current_cursor_seq: i64,
        min_retained_seq: i64,
    },
    #[error("grant revoked: {0}")]
    GrantRevoked(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("idempotency conflict")]
    IdempotencyConflict,
    #[error("stale attempt: {0}")]
    StaleAttempt(String),
    #[error("run already active: {0}")]
    RunAlreadyActive(String),
    #[error("already terminal")]
    AlreadyTerminal(Box<Snapshot>),
    #[error("reconciliation required: {0}")]
    ReconciliationRequired(String),
    #[error("decision conflict: {0}")]
    DecisionConflict(String),
    #[error("decision closed: {0}")]
    DecisionClosed(String),
    #[error("evidence unavailable: {0}")]
    EvidenceUnavailable(String),
    #[error("service draining")]
    ServiceDraining,
    #[error("internal error: {0}")]
    Internal(String),
    #[error(transparent)]
    Execution(#[from] ExecutionError),
}

impl RunError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Execution(err) => err.code(),
            Self::InvalidRequest(_) => "invalid_request",
            Self::InvalidCursor(_) => "invalid_cursor",
            Self::CursorExpired { .. } => "cursor_expired",
            Self::GrantRevoked(_) => "grant_revoked",
            Self::NotFound(_) => "not_found",
            Self::IdempotencyConflict => "idempotency_conflict",
            Self::StaleAttempt(_) => "stale_attempt",
            Self::RunAlreadyActive(_) => "run_already_active",
            Self::AlreadyTerminal(_) => "already_terminal",
            Self::ReconciliationRequired(_) => "reconciliation_required",
            Self::DecisionConflict(_) => "decision_conflict",
            Self::DecisionClosed(_) => "decision_closed",
            Self::EvidenceUnavailable(_) => "evidence_unavailable",
            Self::ServiceDraining => "service_draining",
            Self::Internal(_) => "internal_error",
        }
    }
}

impl From<AdmissionError> for RunError {
    fn from(err: AdmissionError) -> Self {
        match err {
            AdmissionError::InvalidRequest(msg) => Self::InvalidRequest(msg),
            AdmissionError::GrantRevoked(msg) => Self::GrantRevoked(msg),
            AdmissionError::NotFound(msg) => Self::NotFound(msg),
            AdmissionError::IdempotencyConflict => Self::IdempotencyConflict,
            AdmissionError::ServiceDraining => Self::ServiceDraining,
            AdmissionError::Internal(msg) => Self::Internal(msg),
            AdmissionError::Execution(err) => Self::Execution(err),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    Admitted,
    StateChanged,
    CancelRequested,
    DecisionRequested,
    DecisionResolved,
    Settled,
}

impl EventKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Admitted => "admitted",
            Self::StateChanged => "state_changed",
            Self::CancelRequested => "cancel_requested",
            Self::DecisionRequested => "decision_requested",
            Self::DecisionResolved => "decision_resolved",
            Self::Settled => "settled",
        }
    }
}

/// Validates a watch cursor `after` against a run's current `cursor_seq` and `min_retained_seq`.
///
/// - `after < 0` or `after > MAX_CURSOR` or `after > cursor_seq` => `invalid_cursor`
/// - `after + 1 < min_retained_seq` => `cursor_expired` with current cursor and retained floor
pub fn validate_cursor(after: i64, cursor_seq: i64, min_retained_seq: i64) -> Result<(), RunError> {
    if !(0..=MAX_CURSOR).contains(&after) {
        return Err(RunError::InvalidCursor(
            "cursor must be an integer in 0..=9007199254740991".into(),
        ));
    }
    if after > cursor_seq {
        return Err(RunError::InvalidCursor(format!(
            "cursor {after} is ahead of current cursor {cursor_seq}"
        )));
    }
    if after.saturating_add(1) < min_retained_seq {
        return Err(RunError::CursorExpired {
            current_cursor_seq: cursor_seq,
            min_retained_seq,
        });
    }
    Ok(())
}

/// Validates a run state transition and its associated decision/outcome invariants
/// against the frozen `runs.md` and `core.schema.json` contracts.
pub fn validate_state_transition(
    current: RunState,
    next: RunState,
    decision: Option<&DecisionPrompt>,
    outcome: Option<&Outcome>,
) -> Result<(), RunError> {
    if !current.can_transition_to(next) {
        return Err(RunError::InvalidRequest(format!(
            "invalid run transition from {} to {}",
            current.as_str(),
            next.as_str()
        )));
    }
    if next == RunState::WaitingForInput {
        if decision.is_none() {
            return Err(RunError::InvalidRequest(
                "waiting_for_input requires a pending decision".into(),
            ));
        }
    } else if decision.is_some() {
        return Err(RunError::InvalidRequest(
            "decision is only valid in waiting_for_input state".into(),
        ));
    }

    if next.is_terminal() {
        let Some(outcome) = outcome else {
            return Err(RunError::InvalidRequest(
                "terminal state requires an outcome".into(),
            ));
        };
        if outcome.state.to_run_state() != next {
            return Err(RunError::InvalidRequest(
                "outcome state must match terminal run state".into(),
            ));
        }
        validate_outcome(outcome)?;
    } else if outcome.is_some() {
        return Err(RunError::InvalidRequest(
            "nonterminal state must not carry an outcome".into(),
        ));
    }
    Ok(())
}

pub fn validate_outcome(outcome: &Outcome) -> Result<(), RunError> {
    match outcome.state {
        TerminalOutcomeState::Succeeded => {
            if outcome.reason.is_some() {
                return Err(RunError::InvalidRequest(
                    "succeeded outcome must have null reason".into(),
                ));
            }
            if outcome.report.is_none() {
                return Err(RunError::InvalidRequest(
                    "succeeded outcome must include a verified report reference".into(),
                ));
            }
            if outcome.reconciliation_required {
                return Err(RunError::InvalidRequest(
                    "succeeded outcome cannot set reconciliation_required".into(),
                ));
            }
        }
        TerminalOutcomeState::Failed
        | TerminalOutcomeState::Cancelled
        | TerminalOutcomeState::Interrupted => {
            if outcome.reason.as_deref().is_none_or(str::is_empty) {
                return Err(RunError::InvalidRequest(
                    "non-succeeded terminal outcome requires a non-empty reason".into(),
                ));
            }
            if outcome.report.is_some() {
                return Err(RunError::InvalidRequest(
                    "non-succeeded terminal outcome must not expose a report".into(),
                ));
            }
            if outcome.reconciliation_required && outcome.state != TerminalOutcomeState::Interrupted
            {
                return Err(RunError::InvalidRequest(
                    "reconciliation_required is only valid on interrupted outcomes".into(),
                ));
            }
        }
    }
    Ok(())
}

pub fn build_event(
    run_id: Uuid,
    seq: i64,
    kind: EventKind,
    state: RunState,
    occurred_at: String,
) -> Event {
    Event {
        run_id,
        seq,
        event_type: kind.as_str().to_string(),
        state,
        occurred_at,
        extra: Default::default(),
    }
}

/// Versioned, decoded semantic payload for `retry` idempotency comparison.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SemanticRetryPayload {
    pub version: i64,
    pub target_run_id: Uuid,
}

impl SemanticRetryPayload {
    pub fn new(target_run_id: Uuid) -> Self {
        Self {
            version: SEMANTIC_RETRY_PAYLOAD_VERSION,
            target_run_id,
        }
    }
}

pub fn check_retry_replay_equivalence(
    stored: &SemanticRetryPayload,
    incoming: &SemanticRetryPayload,
) -> Result<(), RunError> {
    if stored == incoming {
        Ok(())
    } else {
        Err(RunError::IdempotencyConflict)
    }
}

/// Durable publication/effect journal phase for a run per `outcomes.md`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JournalPhase {
    EffectAbsent,
    IntentRecorded,
    PublishedOwned,
    Ambiguous,
    ReceiptCommitted,
}

impl JournalPhase {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::EffectAbsent => "none",
            Self::IntentRecorded => "intent_recorded",
            Self::PublishedOwned => "published_owned",
            Self::Ambiguous => "ambiguous",
            Self::ReceiptCommitted => "receipt_committed",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "none" => Some(Self::EffectAbsent),
            "intent_recorded" => Some(Self::IntentRecorded),
            "published_owned" => Some(Self::PublishedOwned),
            "ambiguous" => Some(Self::Ambiguous),
            "receipt_committed" => Some(Self::ReceiptCommitted),
            _ => None,
        }
    }

    pub fn is_ambiguous_on_restart(self) -> bool {
        matches!(self, Self::Ambiguous | Self::IntentRecorded)
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct JournalRecord {
    pub phase: Option<JournalPhase>,
    pub target_id: Option<String>,
    pub expected_sha256: Option<String>,
    pub checks: Vec<Check>,
    pub evidence: Vec<EvidenceRef>,
    pub report: Option<ArtifactRef>,
}

impl JournalRecord {
    pub fn effective_phase(&self) -> JournalPhase {
        self.phase.unwrap_or(JournalPhase::EffectAbsent)
    }

    pub fn all_checks_passed(&self) -> bool {
        !self.checks.is_empty() && self.checks.iter().all(|c| c.status == "passed")
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum RecoveryAction {
    NoChange,
    Settle {
        state: RunState,
        outcome: Outcome,
        mark_receipt_committed: bool,
    },
}

/// Applies the frozen `runs.md` and `outcomes.md` restart recovery classification
/// for one nonterminal run. Never creates new attempts.
pub fn classify_restart_run(
    snapshot: &Snapshot,
    now_is_past_decision_expiry: bool,
    grants_active: bool,
    journal: &JournalRecord,
) -> RecoveryAction {
    match snapshot.state {
        RunState::Queued => {
            if snapshot.cancel_requested {
                RecoveryAction::Settle {
                    state: RunState::Cancelled,
                    outcome: cancelled_outcome("stop_requested", vec![], vec![]),
                    mark_receipt_committed: false,
                }
            } else {
                RecoveryAction::NoChange
            }
        }
        RunState::WaitingForInput => {
            if snapshot.cancel_requested {
                RecoveryAction::Settle {
                    state: RunState::Cancelled,
                    outcome: cancelled_outcome("stop_requested", vec![], vec![]),
                    mark_receipt_committed: false,
                }
            } else if now_is_past_decision_expiry {
                RecoveryAction::Settle {
                    state: RunState::Failed,
                    outcome: Outcome {
                        state: TerminalOutcomeState::Failed,
                        reason: Some("decision_expired".into()),
                        checks: vec![],
                        report: None,
                        evidence: vec![],
                        reconciliation_required: false,
                        extra: Default::default(),
                    },
                    mark_receipt_committed: false,
                }
            } else {
                RecoveryAction::NoChange
            }
        }
        RunState::Running | RunState::Verifying => {
            let phase = journal.effective_phase();
            // Step 1: classify ownership. Ambiguous ownership or settlement ALWAYS requires
            // reconciliation and blocks retry, even when Stop was requested.
            if phase.is_ambiguous_on_restart() {
                return RecoveryAction::Settle {
                    state: RunState::Interrupted,
                    outcome: Outcome {
                        state: TerminalOutcomeState::Interrupted,
                        reason: Some("reconciliation_required".into()),
                        checks: journal.checks.clone(),
                        report: None,
                        evidence: journal.evidence.clone(),
                        reconciliation_required: true,
                        extra: Default::default(),
                    },
                    mark_receipt_committed: false,
                };
            }

            // Step 2: ownership is proven or effect is proven absent.
            // Stop wins over publication if no final receipt was committed yet.
            if snapshot.cancel_requested {
                return RecoveryAction::Settle {
                    state: RunState::Cancelled,
                    outcome: cancelled_outcome(
                        "stop_requested",
                        journal.checks.clone(),
                        journal.evidence.clone(),
                    ),
                    mark_receipt_committed: false,
                };
            }

            if !grants_active {
                return RecoveryAction::Settle {
                    state: RunState::Failed,
                    outcome: Outcome {
                        state: TerminalOutcomeState::Failed,
                        reason: Some("grant_revoked".into()),
                        checks: journal.checks.clone(),
                        report: None,
                        evidence: journal.evidence.clone(),
                        reconciliation_required: false,
                        extra: Default::default(),
                    },
                    mark_receipt_committed: false,
                };
            }

            if snapshot.state == RunState::Verifying
                && phase == JournalPhase::PublishedOwned
                && journal.all_checks_passed()
                && journal.report.is_some()
            {
                return RecoveryAction::Settle {
                    state: RunState::Succeeded,
                    outcome: Outcome {
                        state: TerminalOutcomeState::Succeeded,
                        reason: None,
                        checks: journal.checks.clone(),
                        report: journal.report.clone(),
                        evidence: journal.evidence.clone(),
                        reconciliation_required: false,
                        extra: Default::default(),
                    },
                    mark_receipt_committed: true,
                };
            }

            // Otherwise settle as interrupted (owned blob without success receipt stays quarantined).
            RecoveryAction::Settle {
                state: RunState::Interrupted,
                outcome: Outcome {
                    state: TerminalOutcomeState::Interrupted,
                    reason: Some("service_restarted".into()),
                    checks: journal.checks.clone(),
                    report: None,
                    evidence: journal.evidence.clone(),
                    reconciliation_required: false,
                    extra: Default::default(),
                },
                mark_receipt_committed: false,
            }
        }
        RunState::Succeeded | RunState::Failed | RunState::Cancelled | RunState::Interrupted => {
            RecoveryAction::NoChange
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum StopAction {
    AlreadyCancelledInFlight,
    MarkCancelRequested,
    SettleCancelled(Outcome),
}

pub fn evaluate_stop(snapshot: &Snapshot) -> Result<StopAction, RunError> {
    if snapshot.state.is_terminal() {
        return Err(RunError::AlreadyTerminal(Box::new(snapshot.clone())));
    }
    match snapshot.state {
        RunState::Queued | RunState::WaitingForInput => Ok(StopAction::SettleCancelled(
            cancelled_outcome("stop_requested", vec![], vec![]),
        )),
        RunState::Running | RunState::Verifying => {
            if snapshot.cancel_requested {
                Ok(StopAction::AlreadyCancelledInFlight)
            } else {
                Ok(StopAction::MarkCancelRequested)
            }
        }
        RunState::Succeeded | RunState::Failed | RunState::Cancelled | RunState::Interrupted => {
            Err(RunError::AlreadyTerminal(Box::new(snapshot.clone())))
        }
    }
}

pub fn validate_retry_target(
    target: &Snapshot,
    latest: &Snapshot,
    any_active: bool,
    any_unresolved_effect: bool,
) -> Result<(), RunError> {
    if target.run_id != latest.run_id {
        return Err(RunError::StaleAttempt(format!(
            "target run {} is not the latest attempt {}",
            target.run_id, latest.run_id
        )));
    }
    if any_unresolved_effect {
        return Err(RunError::ReconciliationRequired(
            "task has an unresolved prior effect requiring reconciliation".into(),
        ));
    }
    if any_active {
        return Err(RunError::RunAlreadyActive(
            "task already has an active nonterminal attempt".into(),
        ));
    }
    match target.state {
        RunState::Succeeded => Err(RunError::AlreadyTerminal(Box::new(target.clone()))),
        RunState::Failed | RunState::Cancelled | RunState::Interrupted => Ok(()),
        RunState::Queued | RunState::Running | RunState::WaitingForInput | RunState::Verifying => {
            Err(RunError::RunAlreadyActive(
                "target run is still active".into(),
            ))
        }
    }
}

fn cancelled_outcome(reason: &str, checks: Vec<Check>, evidence: Vec<EvidenceRef>) -> Outcome {
    Outcome {
        state: TerminalOutcomeState::Cancelled,
        reason: Some(reason.into()),
        checks,
        report: None,
        evidence,
        reconciliation_required: false,
        extra: Default::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursor_validation_enforces_retention_and_upper_bound() {
        // Default retention floor 1: after=0 is valid (wants seq >= 1), after=3 is valid (at head)
        assert!(validate_cursor(0, 3, 1).is_ok());
        assert!(validate_cursor(3, 3, 1).is_ok());
        // Ahead of head => invalid_cursor
        assert!(matches!(
            validate_cursor(4, 3, 1),
            Err(RunError::InvalidCursor(_))
        ));
        // Negative => invalid_cursor
        assert!(matches!(
            validate_cursor(-1, 3, 1),
            Err(RunError::InvalidCursor(_))
        ));
        // Retention floor 4: after=3 needs seq >= 4 (retained); after=2 needs seq 3 (expired)
        assert!(validate_cursor(3, 7, 4).is_ok());
        assert_eq!(
            validate_cursor(2, 7, 4),
            Err(RunError::CursorExpired {
                current_cursor_seq: 7,
                min_retained_seq: 4,
            })
        );
    }

    #[test]
    fn state_transition_table_matches_contract() {
        assert!(RunState::Queued.can_transition_to(RunState::Running));
        assert!(RunState::Queued.can_transition_to(RunState::Cancelled));
        assert!(RunState::Queued.can_transition_to(RunState::Failed));
        assert!(!RunState::Queued.can_transition_to(RunState::Succeeded));
        assert!(!RunState::Queued.can_transition_to(RunState::Interrupted));

        assert!(RunState::Running.can_transition_to(RunState::WaitingForInput));
        assert!(RunState::Running.can_transition_to(RunState::Verifying));
        assert!(RunState::Running.can_transition_to(RunState::Interrupted));
        assert!(!RunState::Running.can_transition_to(RunState::Succeeded));

        assert!(RunState::WaitingForInput.can_transition_to(RunState::Running));
        assert!(RunState::WaitingForInput.can_transition_to(RunState::Cancelled));
        assert!(RunState::WaitingForInput.can_transition_to(RunState::Failed));
        assert!(!RunState::WaitingForInput.can_transition_to(RunState::Interrupted));

        assert!(RunState::Verifying.can_transition_to(RunState::Succeeded));
        assert!(RunState::Verifying.can_transition_to(RunState::Interrupted));
        assert!(!RunState::Verifying.can_transition_to(RunState::Running));

        for terminal in [
            RunState::Succeeded,
            RunState::Failed,
            RunState::Cancelled,
            RunState::Interrupted,
        ] {
            assert!(terminal.is_terminal());
            assert!(!terminal.can_transition_to(RunState::Running));
            assert!(!terminal.can_transition_to(RunState::Cancelled));
        }
    }

    fn base_snapshot(state: RunState, cancel_requested: bool) -> Snapshot {
        Snapshot {
            task_id: Uuid::new_v4(),
            run_id: Uuid::new_v4(),
            attempt_number: 1,
            parent_run_id: None,
            state,
            cancel_requested,
            cursor_seq: 2,
            min_retained_seq: 1,
            decision: None,
            outcome: None,
            extra: Default::default(),
        }
    }

    #[test]
    fn restart_classification_enforces_ambiguous_stop_grant_and_owned_verifying_rules() {
        // Ambiguous ownership wins even over Stop.
        let active_stop = base_snapshot(RunState::Verifying, true);
        let ambig_journal = JournalRecord {
            phase: Some(JournalPhase::Ambiguous),
            ..Default::default()
        };
        match classify_restart_run(&active_stop, false, true, &ambig_journal) {
            RecoveryAction::Settle { state, outcome, .. } => {
                assert_eq!(state, RunState::Interrupted);
                assert!(outcome.reconciliation_required);
                assert_eq!(outcome.reason.as_deref(), Some("reconciliation_required"));
                assert!(outcome.report.is_none());
            }
            other => panic!("expected ambiguous interrupted, got {other:?}"),
        }

        // Owned verifying + Stop => Cancelled, no report exposed.
        let owned_journal = JournalRecord {
            phase: Some(JournalPhase::PublishedOwned),
            checks: vec![Check {
                code: "citation_resolves".into(),
                status: "passed".into(),
                evidence: vec![],
                extra: Default::default(),
            }],
            report: Some(ArtifactRef {
                ref_id: Uuid::new_v4(),
                sha256: Some("a".repeat(64)),
                kind: Some("report".into()),
            }),
            ..Default::default()
        };
        match classify_restart_run(&active_stop, false, true, &owned_journal) {
            RecoveryAction::Settle { state, outcome, .. } => {
                assert_eq!(state, RunState::Cancelled);
                assert!(outcome.report.is_none());
                assert!(!outcome.reconciliation_required);
            }
            other => panic!("expected cancelled, got {other:?}"),
        }

        // Owned verifying + revoked grant => Failed(grant_revoked), no report exposed.
        let active_no_stop = base_snapshot(RunState::Verifying, false);
        match classify_restart_run(&active_no_stop, false, false, &owned_journal) {
            RecoveryAction::Settle { state, outcome, .. } => {
                assert_eq!(state, RunState::Failed);
                assert_eq!(outcome.reason.as_deref(), Some("grant_revoked"));
                assert!(outcome.report.is_none());
            }
            other => panic!("expected failed grant_revoked, got {other:?}"),
        }

        // Owned verifying + active grants + no Stop + passed checks => Succeeded with report!
        match classify_restart_run(&active_no_stop, false, true, &owned_journal) {
            RecoveryAction::Settle {
                state,
                outcome,
                mark_receipt_committed,
            } => {
                assert_eq!(state, RunState::Succeeded);
                assert!(mark_receipt_committed);
                assert!(outcome.report.is_some());
                assert!(outcome.reason.is_none());
            }
            other => panic!("expected succeeded, got {other:?}"),
        }

        // Waiting with expired decision => Failed(decision_expired).
        let waiting = base_snapshot(RunState::WaitingForInput, false);
        match classify_restart_run(&waiting, true, true, &JournalRecord::default()) {
            RecoveryAction::Settle { state, outcome, .. } => {
                assert_eq!(state, RunState::Failed);
                assert_eq!(outcome.reason.as_deref(), Some("decision_expired"));
            }
            other => panic!("expected decision_expired, got {other:?}"),
        }
    }

    #[test]
    fn retry_target_prioritizes_stale_attempt_over_active_successor() {
        let old = base_snapshot(RunState::Cancelled, true);
        let mut latest = base_snapshot(RunState::Queued, false);
        latest.attempt_number = 2;
        latest.parent_run_id = Some(old.run_id);

        // Retrying old run while successor is queued/active => stale_attempt.
        assert!(matches!(
            validate_retry_target(&old, &latest, true, false),
            Err(RunError::StaleAttempt(_))
        ));
        // Retrying the active latest run itself => run_already_active.
        assert!(matches!(
            validate_retry_target(&latest, &latest, true, false),
            Err(RunError::RunAlreadyActive(_))
        ));
        // Retrying an eligible latest run with an unresolved prior effect => reconciliation_required.
        let failed_latest = base_snapshot(RunState::Failed, false);
        assert!(matches!(
            validate_retry_target(&failed_latest, &failed_latest, false, true),
            Err(RunError::ReconciliationRequired(_))
        ));
    }
}
