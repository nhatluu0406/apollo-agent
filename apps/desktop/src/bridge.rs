//! Typed commands between the bundled renderer and the shared client (contract 4.1 to 4.4, 4.7).
//!
//! The command list is repeated in `build.rs` and `capabilities/desktop-core.json`. A command that
//! is missing from either one is rejected before it reaches this module.

mod custody;
mod mutations;

use std::future::Future;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use apollo_client::connect::ApiClient;
use apollo_client::ClientError;
use apollo_core::provisioning::validate_opaque_id;
use apollo_core::wire::{
    Content, DataEnvelope, Discovery, ProjectList, ProjectRecord, RunState, RunSummary,
    RunSummaryPage, Snapshot, SourceList, SourceRecord, Status,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::ipc::{Invoke, InvokeBody, Request};
use tauri::{State, Url, WebviewWindow, Wry};
use uuid::Uuid;

use self::custody::Custody;
use crate::attach::AttachGeneration;
use crate::shell::{is_bundled_origin, MAIN_WINDOW};

const MAX_MESSAGE_CHARS: usize = 2048;
const MAX_SUMMARY_LIMIT: i64 = 100;
const MAX_CURSOR_LEN: usize = 512;

/// The attached runner that serves every command, and what the owner started on its profile.
pub struct Bridge {
    state: Mutex<BridgeState>,
    /// Held while a native dialog is open.
    dialog: tokio::sync::Mutex<()>,
    pick_lifetime: Duration,
}

/// One lock for both parts, so the custody always belongs to the attached profile.
struct BridgeState {
    attached: Attached,
    custody: Custody,
}

#[derive(Clone)]
struct Attached {
    g: u64,
    client: ApiClient,
    profile_id: Uuid,
    max_request_bytes: usize,
}

impl From<AttachGeneration> for Attached {
    fn from(generation: AttachGeneration) -> Self {
        let limit = generation.capabilities.limits.max_request_bytes;
        Self {
            g: generation.g,
            client: generation.client,
            profile_id: generation.profile_id,
            max_request_bytes: usize::try_from(limit).unwrap_or(0),
        }
    }
}

impl Bridge {
    pub fn new(generation: AttachGeneration) -> Self {
        Self {
            state: Mutex::new(BridgeState {
                attached: generation.into(),
                custody: Custody::default(),
            }),
            dialog: tokio::sync::Mutex::default(),
            pick_lifetime: custody::PICK_LIFETIME,
        }
    }

    /// Shorten how long a pick stays valid. No command reaches this.
    pub fn with_pick_lifetime(mut self, lifetime: Duration) -> Self {
        self.pick_lifetime = lifetime.min(custody::PICK_LIFETIME);
        self
    }

    /// Serve a new attach generation. This sends nothing. Picks and intents stay with their profile,
    /// so a different profile starts without any.
    pub fn attach(&self, generation: AttachGeneration) {
        let mut state = self.state();
        if state.attached.profile_id != generation.profile_id {
            state.custody = Custody::default();
        }
        state.attached = generation.into();
    }

    /// Never hold this guard across an await.
    fn state(&self) -> MutexGuard<'_, BridgeState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The service `data` value with the attach generation that produced it.
#[derive(Debug, Serialize)]
pub struct Reading<T> {
    g: u64,
    data: T,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Disposition {
    /// A definite answer, from the service or from the argument check.
    Rejected,
    /// The attached runner could not answer.
    Unavailable,
    /// The mutation may have taken effect.
    Unknown,
}

#[derive(Debug, Clone, Serialize)]
pub struct BridgeError {
    code: String,
    message: String,
    details: Value,
    disposition: Disposition,
}

impl BridgeError {
    fn rejected(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            details: json!({}),
            disposition: Disposition::Rejected,
        }
    }

    /// Keep the typed code. Text leaves Rust only when the service wrote it for the caller.
    fn from_client(err: &ClientError, discovery: &Discovery) -> Self {
        if matches!(err, ClientError::UntypedResponse(_)) {
            return Self {
                disposition: Disposition::Unavailable,
                ..Self::rejected(
                    "invalid_response",
                    "The runner sent an answer Apollo does not recognize.",
                )
            };
        }
        let code = err.code();
        let details = match (code, err.details()) {
            // The snapshot is typed service data, the same as a run read.
            ("already_terminal", _) => err
                .already_terminal_snapshot()
                .map_or_else(|| json!({}), |snapshot| json!(snapshot)),
            (
                "cursor_expired"
                | "invalid_request"
                | "protocol_major_incompatible"
                | "protocol_minor_unsupported",
                Some(details),
            ) => redact_value(details, discovery),
            _ => json!({}),
        };
        let (message, disposition) = match unavailable_message(code) {
            Some(message) => (message.to_string(), Disposition::Unavailable),
            None if code == "internal_error" => (
                "The runner reported an internal error.".to_string(),
                Disposition::Rejected,
            ),
            None => (redact(&err.message(), discovery), Disposition::Rejected),
        };
        Self {
            code: code.to_string(),
            message,
            details,
            disposition,
        }
    }

    /// As `from_client`, for a request that can change state. Only a definite service answer rules
    /// the change out.
    fn from_mutation(err: &ClientError, discovery: &Discovery) -> Self {
        let error = Self::from_client(err, discovery);
        match error.code.as_str() {
            "transport_interrupted" | "invalid_response" | "internal_error" => {
                Self::unconfirmed(&error.code)
            }
            _ => error,
        }
    }

    fn unconfirmed(code: &str) -> Self {
        Self {
            disposition: Disposition::Unknown,
            ..Self::rejected(
                code,
                "The runner did not confirm this action. It may have taken effect.",
            )
        }
    }
}

/// Fixed text for failures of the attachment itself. The client text can name paths and addresses.
fn unavailable_message(code: &str) -> Option<&'static str> {
    Some(match code {
        "transport_interrupted" | "discovery_unreadable" => "The Apollo runner is not answering.",
        "service_draining" => "The Apollo runner is stopping.",
        "service_unavailable" => "The Apollo runner is not available.",
        "invalid_credential" | "instance_mismatch" | "invalid_host" | "origin_not_allowed" => {
            "The Apollo runner did not accept this connection."
        }
        "protocol_major_incompatible" | "protocol_minor_unsupported" => {
            "This Apollo Desktop and the runner use different protocol versions."
        }
        code if code.starts_with("profile_") => "The Apollo data folder could not be verified.",
        _ => return None,
    })
}

/// Remove connection secrets and the Windows account folder from service text.
fn redact(text: &str, discovery: &Discovery) -> String {
    if text.contains("-----BEGIN") {
        return "[redacted]".into();
    }
    let mut text = text
        .replace(&discovery.bearer_token, "[redacted]")
        .replace(
            &format!("{}:{}", discovery.host, discovery.port),
            "[runner]",
        )
        .replace(&format!(":{}", discovery.port), ":[port]");
    if let Some(home) = std::env::var("USERPROFILE").ok().filter(|h| !h.is_empty()) {
        text = text.replace(&home, "%USERPROFILE%");
    }
    text.chars().take(MAX_MESSAGE_CHARS).collect()
}

fn redact_value(value: &Value, discovery: &Discovery) -> Value {
    match value {
        Value::String(text) => redact(text, discovery).into(),
        Value::Array(items) => items.iter().map(|v| redact_value(v, discovery)).collect(),
        Value::Object(fields) => fields
            .iter()
            .map(|(name, v)| (redact(name, discovery), redact_value(v, discovery)))
            .collect::<serde_json::Map<_, _>>()
            .into(),
        Value::Number(n) if n.as_u64() == Some(discovery.port.into()) => "[port]".into(),
        other => other.clone(),
    }
}

/// Check the sender, then the arguments. Every command starts here.
fn accept<A: DeserializeOwned>(
    window: &WebviewWindow,
    request: &Request<'_>,
) -> Result<A, BridgeError> {
    check_sender(window.label(), window.url().ok().as_ref())?;
    parse_args(request.body())
}

/// Send exactly one shared-client request for an accepted command.
async fn call<A, T, F>(
    window: &WebviewWindow,
    request: &Request<'_>,
    bridge: &Bridge,
    failed: fn(&ClientError, &Discovery) -> BridgeError,
    send: impl FnOnce(ApiClient, A) -> F,
) -> Result<Reading<T>, BridgeError>
where
    A: DeserializeOwned,
    F: Future<Output = Result<DataEnvelope<T>, ClientError>>,
{
    let args = accept(window, request)?;
    let Attached { g, client, .. } = bridge.state().attached.clone();
    match send(client.clone(), args).await {
        Ok(envelope) => Ok(Reading {
            g,
            data: envelope.data,
        }),
        Err(err) => Err(failed(&err, &client.discovery())),
    }
}

fn check_sender(label: &str, url: Option<&Url>) -> Result<(), BridgeError> {
    if label == MAIN_WINDOW && url.is_some_and(is_bundled_origin) {
        return Ok(());
    }
    Err(BridgeError::rejected(
        "sender_rejected",
        "Only the Apollo window can use this command.",
    ))
}

fn parse_args<A: DeserializeOwned>(body: &InvokeBody) -> Result<A, BridgeError> {
    let invalid = |message: String| {
        let message: String = message.chars().take(MAX_MESSAGE_CHARS).collect();
        BridgeError::rejected("invalid_request", message)
    };
    match body {
        // Structs also accept arrays in serde. Commands take named arguments only.
        InvokeBody::Json(value @ Value::Object(_)) => {
            A::deserialize(value).map_err(|err| invalid(err.to_string()))
        }
        _ => Err(invalid("arguments must be a JSON object".into())),
    }
}

#[derive(Deserialize)]
#[serde(try_from = "String")]
struct OpaqueId(String);

impl TryFrom<String> for OpaqueId {
    type Error = String;

    fn try_from(raw: String) -> Result<Self, String> {
        validate_opaque_id("id", &raw).map_err(|err| err.to_string())?;
        Ok(Self(raw))
    }
}

/// Cursors are unpadded base64url, so a valid one needs no query encoding.
#[derive(Deserialize)]
#[serde(try_from = "String")]
struct Cursor(String);

impl TryFrom<String> for Cursor {
    type Error = String;

    fn try_from(raw: String) -> Result<Self, String> {
        let valid = (1..=MAX_CURSOR_LEN).contains(&raw.len())
            && raw
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'));
        valid
            .then_some(Self(raw))
            .ok_or_else(|| "cursor must be a value returned as next_cursor".into())
    }
}

#[derive(Deserialize)]
#[serde(try_from = "i64")]
struct Limit(i64);

impl TryFrom<i64> for Limit {
    type Error = String;

    fn try_from(raw: i64) -> Result<Self, String> {
        (1..=MAX_SUMMARY_LIMIT)
            .contains(&raw)
            .then_some(Self(raw))
            .ok_or_else(|| format!("limit must be between 1 and {MAX_SUMMARY_LIMIT}"))
    }
}

#[derive(Deserialize)]
#[serde(try_from = "Vec<RunState>")]
struct States(Vec<RunState>);

impl TryFrom<Vec<RunState>> for States {
    type Error = String;

    fn try_from(raw: Vec<RunState>) -> Result<Self, String> {
        let repeated = raw
            .iter()
            .enumerate()
            .any(|(i, state)| raw[..i].contains(state));
        if raw.is_empty() || repeated {
            return Err("state must list one or more different run states".into());
        }
        Ok(Self(raw))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NoArgs {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProjectArgs {
    project_id: OpaqueId,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SourceArgs {
    project_id: OpaqueId,
    source_id: OpaqueId,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RunArgs {
    run_id: Uuid,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ContentArgs {
    run_id: Uuid,
    ref_id: Uuid,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SummariesArgs {
    state: Option<States>,
    task_id: Option<Uuid>,
    #[serde(default)]
    pending_decisions: bool,
    #[serde(default)]
    terminal_only: bool,
    limit: Option<Limit>,
    cursor: Option<Cursor>,
}

impl SummariesArgs {
    fn query(&self) -> String {
        let mut parts = Vec::new();
        if let Some(States(states)) = &self.state {
            let names: Vec<_> = states.iter().map(|state| state.as_str()).collect();
            parts.push(format!("state={}", names.join(",")));
        }
        if let Some(task_id) = self.task_id {
            parts.push(format!("task_id={task_id}"));
        }
        if self.pending_decisions {
            parts.push("pending_decisions=true".into());
        }
        if self.terminal_only {
            parts.push("terminal_only=true".into());
        }
        if let Some(Limit(limit)) = self.limit {
            parts.push(format!("limit={limit}"));
        }
        if let Some(Cursor(cursor)) = &self.cursor {
            parts.push(format!("cursor={cursor}"));
        }
        parts.join("&")
    }
}

/// Route the commands. Everything else stays unhandled.
pub(crate) fn handler() -> impl Fn(Invoke<Wry>) -> bool + Send + Sync + 'static {
    tauri::generate_handler![
        status_get,
        projects_list,
        project_get,
        sources_list,
        source_get,
        run_get,
        run_summary_get,
        run_summaries_list,
        artifact_get,
        evidence_get,
        mutations::pick_folder,
        mutations::pick_sources,
        mutations::intent_create,
        mutations::intent_send,
        mutations::intent_list,
        mutations::intent_discard,
        mutations::run_stop,
        mutations::decision_answer,
        mutations::project_revoke,
        mutations::source_revoke,
    ]
}

/// Commands that send one service request and return its `data`.
macro_rules! service_commands {
    ($failed:path; $($name:ident($client:ident, $args:ident: $args_type:ty) -> $data:ty { $call:expr })*) => {
        $(
            #[tauri::command]
            pub(super) async fn $name(
                window: WebviewWindow,
                request: Request<'_>,
                bridge: State<'_, Bridge>,
            ) -> Result<Reading<$data>, BridgeError> {
                let send = |$client: ApiClient, $args: $args_type| async move { $call.await };
                crate::bridge::call(&window, &request, &bridge, $failed, send).await
            }
        )*
    };
}
use service_commands;

service_commands! { BridgeError::from_client;
    status_get(client, _args: NoArgs) -> Status { client.status() }
    projects_list(client, _args: NoArgs) -> ProjectList { client.list_projects() }
    project_get(client, args: ProjectArgs) -> ProjectRecord { client.get_project(&args.project_id.0) }
    sources_list(client, args: ProjectArgs) -> SourceList { client.list_sources(&args.project_id.0) }
    source_get(client, args: SourceArgs) -> SourceRecord {
        client.get_source(&args.project_id.0, &args.source_id.0)
    }
    run_get(client, args: RunArgs) -> Snapshot { client.get_run(args.run_id) }
    run_summary_get(client, args: RunArgs) -> RunSummary { client.get_run_summary(args.run_id) }
    run_summaries_list(client, args: SummariesArgs) -> RunSummaryPage {
        client.list_run_summaries(&args.query())
    }
    artifact_get(client, args: ContentArgs) -> Content { client.get_artifact(args.run_id, args.ref_id) }
    evidence_get(client, args: ContentArgs) -> Content { client.get_evidence(args.run_id, args.ref_id) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_main_window_on_the_bundled_origin_is_a_sender() {
        let allowed = |label: &str, url: &str| {
            let result = check_sender(label, Some(&Url::parse(url).unwrap()));
            result.map_err(|err| err.code).err()
        };
        let rejected = Some("sender_rejected".to_string());
        assert_eq!(
            allowed("main", "http://tauri.localhost/index.html#/home"),
            None
        );
        assert_eq!(
            allowed("other", "http://tauri.localhost/index.html"),
            rejected
        );
        assert_eq!(allowed("main", "https://example.com/"), rejected);
        assert_eq!(allowed("main", "about:blank"), rejected);
        assert!(check_sender("main", None).is_err());
    }
}
