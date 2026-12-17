//! Typed read commands between the bundled renderer and the shared client (contract 4.1, 4.2, 4.7).
//!
//! The command list is repeated in `build.rs` and `capabilities/desktop-core.json`. A command that
//! is missing from either one is rejected before it reaches this module.

use std::future::Future;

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

use crate::attach::AttachGeneration;
use crate::shell::{is_bundled_origin, MAIN_WINDOW};

const MAX_MESSAGE_CHARS: usize = 2048;
const MAX_SUMMARY_LIMIT: i64 = 100;
const MAX_CURSOR_LEN: usize = 512;

/// The attached runner that serves every command.
pub struct Bridge {
    g: u64,
    client: ApiClient,
}

impl Bridge {
    pub fn new(generation: AttachGeneration) -> Self {
        Self {
            g: generation.g,
            client: generation.client,
        }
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
}

#[derive(Debug, Serialize)]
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

/// Check the sender, then the arguments, then send exactly one shared-client read.
async fn read<A, T, F>(
    window: &WebviewWindow,
    request: &Request<'_>,
    bridge: &Bridge,
    send: impl FnOnce(ApiClient, A) -> F,
) -> Result<Reading<T>, BridgeError>
where
    A: DeserializeOwned,
    F: Future<Output = Result<DataEnvelope<T>, ClientError>>,
{
    check_sender(window.label(), window.url().ok().as_ref())?;
    let args = parse_args(request.body())?;
    match send(bridge.client.clone(), args).await {
        Ok(envelope) => Ok(Reading {
            g: bridge.g,
            data: envelope.data,
        }),
        Err(err) => Err(BridgeError::from_client(&err, &bridge.client.discovery())),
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

/// One command per row of contract 4.2.
macro_rules! read_commands {
    ($($name:ident($client:ident, $args:ident: $args_type:ty) -> $data:ty { $call:expr })*) => {
        $(
            #[tauri::command]
            async fn $name(
                window: WebviewWindow,
                request: Request<'_>,
                bridge: State<'_, Bridge>,
            ) -> Result<Reading<$data>, BridgeError> {
                read(&window, &request, &bridge, |$client, $args: $args_type| async move {
                    $call.await
                })
                .await
            }
        )*

        /// Route the read commands. Everything else stays unhandled.
        pub(crate) fn handler() -> impl Fn(Invoke<Wry>) -> bool + Send + Sync + 'static {
            tauri::generate_handler![$($name),*]
        }
    };
}

read_commands! {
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
