use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::admission::AdmissionError;
use crate::wire::{DecisionPrompt, Event, Outcome, RunState, Snapshot, TerminalOutcomeState};

pub const MAX_CURSOR: i64 = 9_007_199_254_740_991;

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
    #[error("service draining")]
    ServiceDraining,
    #[error("internal error: {0}")]
    Internal(String),
}

impl RunError {
    pub fn code(&self) -> &'static str {
        match self {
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
}
