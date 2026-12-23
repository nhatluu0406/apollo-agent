use std::collections::HashSet;
use std::fmt;

use serde::de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use thiserror::Error;
use uuid::Uuid;

use crate::execution::{ExecutionError, ExecutionSelection};
use crate::wire::{Event, RunState, Submit};

pub const MAX_IDEMPOTENCY_KEY_LEN: usize = 128;
pub const MAX_PROJECT_ID_LEN: usize = 128;
pub const MAX_SOURCE_ID_LEN: usize = 128;
pub const MAX_GOAL_LEN: usize = 8192;
pub const MAX_SUBMIT_SOURCES: usize = 2;
pub const MAX_REQUEST_BYTES: usize = 16_384;
pub const SEMANTIC_SUBMIT_PAYLOAD_VERSION: i64 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum AdmissionError {
    #[error("invalid request: {0}")]
    InvalidRequest(String),
    #[error("grant revoked: {0}")]
    GrantRevoked(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("idempotency conflict")]
    IdempotencyConflict,
    #[error("service draining")]
    ServiceDraining,
    #[error("internal error: {0}")]
    Internal(String),
    #[error(transparent)]
    Execution(#[from] ExecutionError),
}

impl AdmissionError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Execution(err) => err.code(),
            Self::InvalidRequest(_) => "invalid_request",
            Self::GrantRevoked(_) => "grant_revoked",
            Self::NotFound(_) => "not_found",
            Self::IdempotencyConflict => "idempotency_conflict",
            Self::ServiceDraining => "service_draining",
            Self::Internal(_) => "internal_error",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogicalCommand {
    Submit,
    Retry,
}

impl LogicalCommand {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Submit => "submit",
            Self::Retry => "retry",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct IdempotencyKey(String);

impl IdempotencyKey {
    pub fn parse(raw: &str) -> Result<Self, AdmissionError> {
        if raw.is_empty() || raw.len() > MAX_IDEMPOTENCY_KEY_LEN {
            return Err(AdmissionError::InvalidRequest(
                "idempotency key must be 1..=128 ASCII characters".into(),
            ));
        }
        if !raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-'))
        {
            return Err(AdmissionError::InvalidRequest(
                "idempotency key contains invalid characters".into(),
            ));
        }
        Ok(Self(raw.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CallerContext {
    pub profile_id: Uuid,
    pub can_read_history: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrantStatus {
    Active,
    Revoked,
    NotFound,
}

/// Versioned, decoded semantic payload for `submit` idempotency comparison.
/// Omitted defaults (if any in future minor versions) are expanded into this
/// canonical struct before persistence and comparison.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SemanticSubmitPayload {
    pub version: i64,
    pub project_id: String,
    pub goal: String,
    pub source_ids: Vec<String>,
    /// Canonical execution selection (`null` when omitted). Omitted keeps the v1.0 byte shape
    /// so historical receipts replay unchanged; `profile_revision` is `Some` only when the
    /// caller pinned it explicitly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution: Option<ExecutionSelection>,
    /// Canonical workflow selection. A comparison workflow is stored as `None`, so an omitted
    /// workflow and `{"kind": "comparison"}` replay identically and historical receipts keep
    /// their byte shape.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow: Option<crate::workflows::WorkflowSelection>,
}

impl SemanticSubmitPayload {
    pub fn from_submit(submit: &Submit) -> Result<Self, AdmissionError> {
        Self::from_submit_with_execution(submit, None)
    }

    pub fn from_submit_with_execution(
        submit: &Submit,
        execution: Option<ExecutionSelection>,
    ) -> Result<Self, AdmissionError> {
        validate_submit(submit)?;
        if let Some(selection) = &execution {
            selection.validate()?;
        }
        Ok(Self {
            version: SEMANTIC_SUBMIT_PAYLOAD_VERSION,
            project_id: submit.project_id.clone(),
            goal: submit.goal.clone(),
            source_ids: submit.source_ids.clone(),
            execution,
            workflow: None,
        })
    }

    /// Builds the canonical payload of a 1.1 submit that may select a workflow.
    pub fn from_submit_with_workflow(
        submit: &Submit,
        execution: Option<ExecutionSelection>,
        workflow: Option<crate::workflows::WorkflowSelection>,
    ) -> Result<Self, AdmissionError> {
        use crate::workflows::WorkflowSelection;
        match workflow {
            Some(WorkflowSelection::ReviewedReport(selection)) => {
                if execution.is_some() {
                    return Err(AdmissionError::InvalidRequest(
                        "execution is not allowed with a reviewed_report workflow".into(),
                    ));
                }
                validate_submit_with_limit(submit, crate::workflows::MAX_WORKFLOW_SOURCES)?;
                selection.validate()?;
                Ok(Self {
                    version: SEMANTIC_SUBMIT_PAYLOAD_VERSION,
                    project_id: submit.project_id.clone(),
                    goal: submit.goal.clone(),
                    source_ids: submit.source_ids.clone(),
                    execution: None,
                    workflow: Some(WorkflowSelection::ReviewedReport(selection)),
                })
            }
            Some(WorkflowSelection::Comparison) | None => {
                Self::from_submit_with_execution(submit, execution)
            }
        }
    }

    /// The reviewed report selection of this payload, if any.
    pub fn reviewed_report(&self) -> Option<&crate::workflows::ReviewedReportSelection> {
        self.workflow.as_ref().and_then(|w| w.reviewed_report())
    }
}

pub fn validate_submit(submit: &Submit) -> Result<(), AdmissionError> {
    validate_submit_with_limit(submit, MAX_SUBMIT_SOURCES)
}

/// As [`validate_submit`], with an explicit source count limit.
pub fn validate_submit_with_limit(
    submit: &Submit,
    max_sources: usize,
) -> Result<(), AdmissionError> {
    let project_len = submit.project_id.chars().count();
    if project_len == 0 || project_len > MAX_PROJECT_ID_LEN {
        return Err(AdmissionError::InvalidRequest(
            "project_id must be 1..=128 characters".into(),
        ));
    }
    let goal_len = submit.goal.chars().count();
    if goal_len == 0 || goal_len > MAX_GOAL_LEN {
        return Err(AdmissionError::InvalidRequest(
            "goal must be 1..=8192 characters".into(),
        ));
    }
    if submit.source_ids.is_empty() || submit.source_ids.len() > max_sources {
        return Err(AdmissionError::InvalidRequest(format!(
            "source_ids must contain 1..={max_sources} items"
        )));
    }
    let mut seen = HashSet::with_capacity(submit.source_ids.len());
    for source_id in &submit.source_ids {
        let len = source_id.chars().count();
        if len == 0 || len > MAX_SOURCE_ID_LEN {
            return Err(AdmissionError::InvalidRequest(
                "each source_id must be 1..=128 characters".into(),
            ));
        }
        if !seen.insert(source_id.as_str()) {
            return Err(AdmissionError::InvalidRequest(
                "source_ids must not contain duplicates".into(),
            ));
        }
    }
    Ok(())
}

/// Strictly parses a `Submit` JSON payload:
/// - enforces `MAX_REQUEST_BYTES`
/// - rejects invalid UTF-8, malformed JSON, and trailing data
/// - rejects duplicate JSON object keys at any nesting level
/// - rejects unknown fields via `Submit`'s `#[serde(deny_unknown_fields)]`
/// - validates all schema field constraints
pub(crate) fn parse_strict_json_object(
    bytes: &[u8],
    max_bytes: usize,
    payload_label: &str,
) -> Result<Value, String> {
    if bytes.len() > max_bytes {
        return Err("request body exceeds max_request_bytes".into());
    }
    let text =
        std::str::from_utf8(bytes).map_err(|_| "request body must be valid UTF-8".to_string())?;
    let mut deserializer = serde_json::Deserializer::from_str(text);
    let value = NoDuplicateKeysValue
        .deserialize(&mut deserializer)
        .map_err(|err| format!("invalid JSON body: {err}"))?;
    deserializer
        .end()
        .map_err(|err| format!("trailing JSON content: {err}"))?;
    if !value.is_object() {
        return Err(format!("{payload_label} payload must be a JSON object"));
    }
    Ok(value)
}

/// Strictly parses any request body into a typed value: valid UTF-8, one JSON object, no trailing
/// data and no duplicate keys at any depth. Unknown keys are refused by the target type.
pub fn parse_strict_request<T: serde::de::DeserializeOwned>(
    bytes: &[u8],
    label: &str,
) -> Result<T, String> {
    parse_strict_request_within(bytes, MAX_REQUEST_BYTES, label)
}

/// As [`parse_strict_request`], for a route with its own body limit.
pub fn parse_strict_request_within<T: serde::de::DeserializeOwned>(
    bytes: &[u8],
    max_bytes: usize,
    label: &str,
) -> Result<T, String> {
    let value = parse_strict_json_object(bytes, max_bytes, label)?;
    serde_json::from_value(value).map_err(|err| format!("invalid {label} payload: {err}"))
}

pub fn parse_strict_submit_json(bytes: &[u8]) -> Result<Submit, AdmissionError> {
    let value = parse_strict_json_object(bytes, MAX_REQUEST_BYTES, "submit")
        .map_err(AdmissionError::InvalidRequest)?;
    let submit: Submit = serde_json::from_value(value)
        .map_err(|err| AdmissionError::InvalidRequest(format!("invalid submit payload: {err}")))?;
    validate_submit(&submit)?;
    Ok(submit)
}

pub fn check_caller_history_access(
    caller: &CallerContext,
    expected_profile: Uuid,
) -> Result<(), AdmissionError> {
    if caller.profile_id != expected_profile || !caller.can_read_history {
        return Err(AdmissionError::GrantRevoked(
            "caller lacks profile history access".into(),
        ));
    }
    Ok(())
}

pub fn check_replay_equivalence(
    stored: &SemanticSubmitPayload,
    incoming: &SemanticSubmitPayload,
) -> Result<(), AdmissionError> {
    if stored == incoming {
        Ok(())
    } else {
        Err(AdmissionError::IdempotencyConflict)
    }
}

pub fn authorize_new_submission(
    project: GrantStatus,
    sources: &[(&str, GrantStatus)],
) -> Result<(), AdmissionError> {
    match project {
        GrantStatus::Active => {}
        GrantStatus::Revoked => {
            return Err(AdmissionError::GrantRevoked("project grant revoked".into()));
        }
        GrantStatus::NotFound => {
            return Err(AdmissionError::NotFound("unknown project".into()));
        }
    }
    for (source_id, status) in sources {
        match status {
            GrantStatus::Active => {}
            GrantStatus::Revoked => {
                return Err(AdmissionError::GrantRevoked(format!(
                    "source grant revoked: {source_id}"
                )));
            }
            GrantStatus::NotFound => {
                return Err(AdmissionError::NotFound(format!(
                    "unknown source: {source_id}"
                )));
            }
        }
    }
    Ok(())
}

pub fn initial_admitted_event(run_id: Uuid, occurred_at: String) -> Event {
    Event {
        run_id,
        seq: 1,
        event_type: "admitted".to_string(),
        state: RunState::Queued,
        occurred_at,
        extra: Default::default(),
    }
}

struct NoDuplicateKeysValue;

impl<'de> DeserializeSeed<'de> for NoDuplicateKeysValue {
    type Value = Value;

    fn deserialize<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        deserializer.deserialize_any(NoDuplicateKeysVisitor)
    }
}

struct NoDuplicateKeysVisitor;

impl<'de> Visitor<'de> for NoDuplicateKeysVisitor {
    type Value = Value;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("any valid JSON value without duplicate object keys")
    }

    fn visit_bool<E>(self, v: bool) -> Result<Value, E> {
        Ok(Value::Bool(v))
    }

    fn visit_i64<E>(self, v: i64) -> Result<Value, E> {
        Ok(Value::Number(v.into()))
    }

    fn visit_u64<E>(self, v: u64) -> Result<Value, E> {
        Ok(Value::Number(v.into()))
    }

    fn visit_f64<E>(self, v: f64) -> Result<Value, E>
    where
        E: de::Error,
    {
        serde_json::Number::from_f64(v)
            .map(Value::Number)
            .ok_or_else(|| de::Error::custom("non-finite JSON number"))
    }

    fn visit_str<E>(self, v: &str) -> Result<Value, E> {
        Ok(Value::String(v.to_owned()))
    }

    fn visit_string<E>(self, v: String) -> Result<Value, E> {
        Ok(Value::String(v))
    }

    fn visit_none<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_seq<A>(self, mut seq: A) -> Result<Value, A::Error>
    where
        A: SeqAccess<'de>,
    {
        let mut items = Vec::new();
        while let Some(elem) = seq.next_element_seed(NoDuplicateKeysValue)? {
            items.push(elem);
        }
        Ok(Value::Array(items))
    }

    fn visit_map<A>(self, mut map: A) -> Result<Value, A::Error>
    where
        A: MapAccess<'de>,
    {
        let mut obj = Map::new();
        while let Some(key) = map.next_key::<String>()? {
            if obj.contains_key(&key) {
                return Err(de::Error::custom(format!("duplicate JSON key: {key}")));
            }
            let val = map.next_value_seed(NoDuplicateKeysValue)?;
            obj.insert(key, val);
        }
        Ok(Value::Object(obj))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idempotency_key_validation_matches_contract() {
        assert!(IdempotencyKey::parse("core.compare:001").is_ok());
        assert!(IdempotencyKey::parse("A_z-0.9:x").is_ok());
        assert!(IdempotencyKey::parse(&"a".repeat(128)).is_ok());

        assert!(IdempotencyKey::parse("").is_err());
        assert!(IdempotencyKey::parse(&"a".repeat(129)).is_err());
        assert!(IdempotencyKey::parse(" key").is_err());
        assert!(IdempotencyKey::parse("key ").is_err());
        assert!(IdempotencyKey::parse("key/1").is_err());
        assert!(IdempotencyKey::parse("key\n").is_err());
    }

    #[test]
    fn strict_submit_json_rejects_unknown_and_duplicate_keys() {
        let dup = br#"{"project_id":"p1","project_id":"p1","goal":"g","source_ids":["s1"]}"#;
        assert!(matches!(
            parse_strict_submit_json(dup),
            Err(AdmissionError::InvalidRequest(_))
        ));

        let unknown = br#"{"project_id":"p1","goal":"g","source_ids":["s1"],"extra":true}"#;
        assert!(matches!(
            parse_strict_submit_json(unknown),
            Err(AdmissionError::InvalidRequest(_))
        ));

        let trailing = br#"{"project_id":"p1","goal":"g","source_ids":["s1"]} {}"#;
        assert!(matches!(
            parse_strict_submit_json(trailing),
            Err(AdmissionError::InvalidRequest(_))
        ));

        let dup_sources = br#"{"project_id":"p1","goal":"g","source_ids":["s1","s1"]}"#;
        assert!(matches!(
            parse_strict_submit_json(dup_sources),
            Err(AdmissionError::InvalidRequest(_))
        ));
    }

    #[test]
    fn semantic_equivalence_ignores_key_order_and_json_escapes_but_preserves_source_order() {
        let raw_a =
            br#"{"project_id":"policies","goal":"Compare \"A\" & B","source_ids":["s1","s2"]}"#;
        let raw_b = br#"{"source_ids":["\u00731","s2"],"goal":"Compare \u0022A\u0022 \u0026 B","project_id":"policies"}"#;
        let raw_reordered =
            br#"{"project_id":"policies","goal":"Compare \"A\" & B","source_ids":["s2","s1"]}"#;

        let a =
            SemanticSubmitPayload::from_submit(&parse_strict_submit_json(raw_a).unwrap()).unwrap();
        let b =
            SemanticSubmitPayload::from_submit(&parse_strict_submit_json(raw_b).unwrap()).unwrap();
        let reordered =
            SemanticSubmitPayload::from_submit(&parse_strict_submit_json(raw_reordered).unwrap())
                .unwrap();

        assert!(check_replay_equivalence(&a, &b).is_ok());
        assert_eq!(
            check_replay_equivalence(&a, &reordered),
            Err(AdmissionError::IdempotencyConflict)
        );
    }
}
