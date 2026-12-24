//! Typed commands between the bundled renderer and the shared client (contract 4.1 to 4.7).
//!
//! The command list is repeated in `build.rs` and `capabilities/desktop-core.json`. A command that
//! is missing from either one is rejected before it reaches this module.

mod agents;
mod custody;
mod documents;
mod live;
mod mutations;
mod profile_backup;
mod runner;
mod support;
mod watch;
mod workspace;

use std::collections::{BTreeMap, VecDeque};
use std::future::Future;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use apollo_client::connect::ApiClient;
use apollo_client::ClientError;
use apollo_core::protocol::{Range, Version};
use apollo_core::provisioning::validate_opaque_id;
use apollo_core::wire::{
    Content, DataEnvelope, Discovery, ProjectList, ProjectRecord, RunState, RunSummary,
    RunSummaryPage, Snapshot, SourceList, SourceRecord, Status,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::ipc::{Invoke, InvokeBody, Request};
use tauri::{AppHandle, State, Url, WebviewWindow, Wry};
use uuid::Uuid;

use self::custody::Custody;
use self::watch::Watches;
use crate::attach::{AttachGeneration, RejectedRunner};
use crate::diagnostics::DiagnosticsHandle;
use crate::error::AttachState;
use crate::poll::Scheduler;
use crate::shell::{is_bundled_origin, MAIN_WINDOW};
use crate::support::RootClass;

pub(crate) use self::live::start as start_live;

const MAX_MESSAGE_CHARS: usize = 2048;
const MAX_SUMMARY_LIMIT: i64 = 100;
const MAX_CURSOR_LEN: usize = 512;
/// Error codes kept for `diagnostics_copy`.
const MAX_RECENT_ERRORS: usize = 20;

/// The attached runner that serves every command, and what the owner started on its profile.
pub struct Bridge {
    state: Mutex<BridgeState>,
    /// Held while a native dialog is open.
    dialog: tokio::sync::Mutex<()>,
    pick_lifetime: Duration,
    launch: LaunchFacts,
    /// Set once the window exists. Events go nowhere before that.
    app: OnceLock<AppHandle<Wry>>,
    /// Wakes the live engine after any change of the schedule, the watches or the attachment.
    wake: tokio::sync::Notify,
    /// One attach attempt, Stop runner or Start at a time.
    reattach: tokio::sync::Mutex<()>,
    /// `apollo-runner.exe` of the bundle, for Start. Without it Start fails with `runner_missing`.
    runner: Option<PathBuf>,
    /// How long Stop runner waits for the confirmed process to exit.
    stop_timeout: Duration,
    /// The Desktop writer and the shared preference. Set when the window opens on its profile.
    diagnostics: Option<DiagnosticsHandle>,
    /// One preference change at a time, so a late result never stands for a newer choice.
    diagnostics_update: tokio::sync::Mutex<()>,
    /// How the profile root was chosen, for support copies.
    root_class: RootClass,
}

/// What the launch found out. It does not change while the window is open.
#[derive(Default)]
struct LaunchFacts {
    webview2_version: Option<String>,
}

/// One lock for every part, so the custody, the schedule and the watches always belong to the
/// attached profile and generation.
struct BridgeState {
    attached: Attached,
    custody: Custody,
    link: Link,
    poll: Scheduler,
    watches: Watches,
    /// Discovery instance at the last check, so only a change starts a generation.
    seen_instance: Uuid,
    discovery_checked: Option<Instant>,
    reattach_wanted: bool,
    attach_changed: bool,
    recent_errors: VecDeque<(String, String)>,
    /// Whether the runner of the latest generation was started by this Desktop.
    runner_owned_by_desktop: bool,
    warnings: Vec<&'static str>,
    /// The runner that acknowledged Stop and had not exited when the wait ended. Diagnostics only.
    unconfirmed_pid: Option<u32>,
    /// The handle of that runner, so Start stays disabled while it lives.
    pending_exit: Option<Arc<apollo_client::process::ProcessHandle>>,
    /// Lost Stop with no positive exit evidence. Start stays disabled until attach clears it.
    stop_unresolved: bool,
}

/// Whether the latest generation still serves. Commands keep using its client either way; only
/// automatic work stops.
#[derive(Clone)]
enum Link {
    Attached,
    /// Stop runner is in progress. Nothing automatic runs and mutations are refused.
    Stopping,
    Lost {
        state: AttachState,
        code: Option<String>,
        /// The runner of an `incompatible` observation.
        rejected: Option<RejectedRunner>,
    },
}

#[derive(Clone)]
struct Attached {
    g: u64,
    client: ApiClient,
    profile_root: PathBuf,
    profile_id: Uuid,
    instance_id: Uuid,
    max_request_bytes: usize,
    runner: Arc<RunnerFacts>,
}

/// The display-safe part of a generation's status and capabilities.
struct RunnerFacts {
    service_version: String,
    schema_version: i64,
    protocol_range: Range,
    negotiated: Version,
    features: BTreeMap<String, bool>,
}

impl From<AttachGeneration> for Attached {
    fn from(generation: AttachGeneration) -> Self {
        let limit = generation.capabilities.limits.max_request_bytes;
        Self {
            g: generation.g,
            client: generation.client,
            profile_root: generation.profile_root,
            profile_id: generation.profile_id,
            instance_id: generation.instance_id,
            max_request_bytes: usize::try_from(limit).unwrap_or(0),
            runner: Arc::new(RunnerFacts {
                service_version: generation.service_version,
                schema_version: generation.schema_version,
                protocol_range: generation.protocol_range,
                negotiated: generation.negotiated,
                features: generation.capabilities.features,
            }),
        }
    }
}

impl Bridge {
    pub fn new(generation: AttachGeneration) -> Self {
        let attached = Attached::from(generation);
        Self {
            state: Mutex::new(BridgeState {
                seen_instance: attached.instance_id,
                poll: Scheduler::new(attached.g),
                attached,
                custody: Custody::default(),
                link: Link::Attached,
                watches: Watches::default(),
                discovery_checked: None,
                reattach_wanted: false,
                attach_changed: false,
                recent_errors: VecDeque::new(),
                runner_owned_by_desktop: false,
                warnings: Vec::new(),
                unconfirmed_pid: None,
                pending_exit: None,
                stop_unresolved: false,
            }),
            dialog: tokio::sync::Mutex::default(),
            pick_lifetime: custody::PICK_LIFETIME,
            launch: LaunchFacts::default(),
            app: OnceLock::new(),
            wake: tokio::sync::Notify::new(),
            reattach: tokio::sync::Mutex::default(),
            runner: None,
            stop_timeout: runner::STOP_TIMEOUT,
            diagnostics: None,
            diagnostics_update: tokio::sync::Mutex::default(),
            root_class: RootClass::Unavailable,
        }
    }

    /// The Desktop diagnostics of the profile that the window opens on.
    pub fn with_diagnostics(mut self, diagnostics: DiagnosticsHandle) -> Self {
        self.diagnostics = Some(diagnostics);
        self
    }

    /// Portable or explicit root, named in support copies instead of the path.
    pub fn with_root_class(mut self, root_class: RootClass) -> Self {
        self.root_class = root_class;
        self
    }

    /// The bundle runner that Start spawns.
    pub fn with_runner(mut self, runner: PathBuf) -> Self {
        self.runner = Some(runner);
        self
    }

    /// Shorten the wait for the runner to exit after Stop. No command reaches this.
    pub fn with_stop_timeout(mut self, timeout: Duration) -> Self {
        self.stop_timeout = timeout.min(runner::STOP_TIMEOUT);
        self
    }

    /// Shorten how long a pick stays valid. No command reaches this.
    pub fn with_pick_lifetime(mut self, lifetime: Duration) -> Self {
        self.pick_lifetime = lifetime.min(custody::PICK_LIFETIME);
        self
    }

    /// Record what the launch found, for `attach_get` and `diagnostics_copy`.
    pub fn with_launch(
        mut self,
        runner_owned_by_desktop: bool,
        warnings: Vec<&'static str>,
        webview2_version: Option<String>,
    ) -> Self {
        self.launch = LaunchFacts { webview2_version };
        let state = self.state.get_mut().unwrap_or_else(PoisonError::into_inner);
        state.runner_owned_by_desktop = runner_owned_by_desktop;
        state.warnings = warnings;
        self
    }

    /// Serve a new attach generation. This sends nothing: polling and watches resume on it, and
    /// mutations are never repeated. Picks, intents and watch cursors stay with their profile, so a
    /// different profile starts without any.
    pub fn attach(&self, generation: AttachGeneration) {
        let generation_g = generation.g;
        let (closed, old_g) = {
            let mut state = self.state();
            let old_g = state.attached.g;
            let closed = if state.attached.profile_id != generation.profile_id {
                state.custody = Custody::default();
                state.poll.forget_pages();
                state.watches.close_all()
            } else {
                Vec::new()
            };
            state.attached = generation.into();
            state.seen_instance = state.attached.instance_id;
            state.stop_unresolved = false;
            state.link = Link::Attached;
            let g = state.attached.g;
            state.poll.new_generation(g);
            state.attach_changed = true;
            (closed, old_g)
        };
        for closed in closed {
            watch::emit_closed(self, old_g, &closed, "profile_changed");
        }
        if let Some(diagnostics) = &self.diagnostics {
            diagnostics.emit_attach(generation_g);
        }
        self.wake.notify_one();
    }

    /// Close every watch as `paused`, for a runner shutdown that the owner asked for.
    pub fn pause_watches(&self) {
        let (closed, g) = {
            let mut state = self.state();
            (state.watches.close_all(), state.attached.g)
        };
        for closed in closed {
            watch::emit_closed(self, g, &closed, "paused");
        }
    }

    /// Never hold this guard across an await.
    fn state(&self) -> MutexGuard<'_, BridgeState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Bookkeeping after a request on `attached`. An attach failure stops automatic work on that
    /// generation, and a client that moved to another runner instance asks for a new generation.
    fn observe(&self, attached: &Attached, error: Option<&BridgeError>) {
        if let Some(error) = error {
            self.record_error(&error.code);
            if error.disposition == Disposition::Unavailable {
                self.connection_lost(attached.g, &error.code);
            }
        }
        if attached.client.discovery().instance_id != attached.instance_id {
            let mut state = self.state();
            if state.attached.g == attached.g {
                state.reattach_wanted = true;
                drop(state);
                self.wake.notify_one();
            }
        }
    }

    fn record_error(&self, code: &str) {
        let at = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let mut state = self.state();
        if state.recent_errors.len() == MAX_RECENT_ERRORS {
            state.recent_errors.pop_front();
        }
        state.recent_errors.push_back((at, code.to_string()));
    }

    /// The runner of generation `g` stopped answering. Later generations are not affected.
    fn connection_lost(&self, g: u64, code: &str) {
        if lose(&mut self.state(), g, code) {
            self.wake.notify_one();
        }
    }

    /// A settled intent, Stop, decision or revoke refreshes the visible summaries.
    fn mutation_acknowledged(&self) {
        self.state().poll.mutation_acknowledged();
        self.wake.notify_one();
    }
}

/// Mark generation `g` as disconnected and pause polling. Returns whether `g` was serving.
fn lose(state: &mut BridgeState, g: u64, code: &str) -> bool {
    if state.attached.g != g || !matches!(state.link, Link::Attached) {
        return false;
    }
    state.link = Link::Lost {
        state: AttachState::Disconnected,
        code: Some(code.to_string()),
        rejected: None,
    };
    state.poll.pause();
    state.discovery_checked = None;
    state.attach_changed = true;
    true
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
            // Locate shows what it found instead (documents contract 7). Only that enum passes.
            ("workspace_mismatch", Some(details)) => match details.get("found") {
                Some(Value::String(found)) => json!({ "found": found }),
                _ => json!({}),
            },
            // Profile backup refusals (profile-backup contract 7): an enum and two sizes only.
            ("backup_busy", Some(details)) => match details.get("reason") {
                Some(Value::String(reason))
                    if ["active_runs", "workspace_operation", "backup_running"]
                        .contains(&reason.as_str()) =>
                {
                    json!({ "reason": reason })
                }
                _ => json!({}),
            },
            ("backup_plan_stale", Some(details)) => json!({
                "reviewed_bytes": details.get("reviewed_bytes").and_then(Value::as_u64),
                "current_bytes": details.get("current_bytes").and_then(Value::as_u64),
            }),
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

/// Whether a command only reads or can change state.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Read,
    Mutation,
}

/// Send exactly one shared-client request for an accepted command.
async fn call<A, T, F>(
    window: &WebviewWindow,
    request: &Request<'_>,
    bridge: &Bridge,
    kind: Kind,
    send: impl FnOnce(ApiClient, A) -> F,
) -> Result<Reading<T>, BridgeError>
where
    A: DeserializeOwned,
    F: Future<Output = Result<DataEnvelope<T>, ClientError>>,
{
    let args: A = accept(window, request)?;
    dispatch(bridge, kind, |_| Ok(args), send).await
}

/// Send one request. `prepare` runs under the same lock that selects the client, so what it
/// resolves from bridge state belongs to the profile that receives the request.
async fn dispatch<P, T, F>(
    bridge: &Bridge,
    kind: Kind,
    prepare: impl FnOnce(&BridgeState) -> Result<P, BridgeError>,
    send: impl FnOnce(ApiClient, P) -> F,
) -> Result<Reading<T>, BridgeError>
where
    F: Future<Output = Result<DataEnvelope<T>, ClientError>>,
{
    let (attached, prepared) = {
        let state = bridge.state();
        if kind == Kind::Mutation && matches!(state.link, Link::Stopping) {
            return Err(runner::stopping());
        }
        (state.attached.clone(), prepare(&state)?)
    };
    let result = send(attached.client.clone(), prepared).await;
    match result {
        Ok(envelope) => {
            bridge.observe(&attached, None);
            if kind == Kind::Read && attached.client.discovery().instance_id != attached.instance_id
            {
                let error = BridgeError::rejected(
                    "service_unavailable",
                    "The Apollo runner is not available.",
                );
                return Err(BridgeError {
                    disposition: Disposition::Unavailable,
                    ..error
                });
            }
            if kind == Kind::Mutation {
                bridge.mutation_acknowledged();
            }
            Ok(Reading {
                g: attached.g,
                data: envelope.data,
            })
        }
        Err(err) => {
            let discovery = attached.client.discovery();
            let error = match kind {
                Kind::Read => BridgeError::from_client(&err, &discovery),
                Kind::Mutation => BridgeError::from_mutation(&err, &discovery),
            };
            bridge.observe(&attached, Some(&error));
            Err(error)
        }
    }
}

/// Fail closed when the attached runner does not advertise `feature`, whatever the renderer did.
fn require_feature(state: &BridgeState, feature: &str) -> Result<(), BridgeError> {
    offered(&state.attached.runner.features, feature)
}

fn offered(features: &BTreeMap<String, bool>, feature: &str) -> Result<(), BridgeError> {
    if features.get(feature) == Some(&true) {
        return Ok(());
    }
    Err(BridgeError::rejected(
        "capability_unavailable",
        "This Apollo runner does not offer this feature.",
    ))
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
struct StepArgs {
    run_id: Uuid,
    step: apollo_core::workflows::StepName,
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
        run_step_get,
        profiles_list,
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
        workspace::workspace_get,
        workspace::workspace_check,
        workspace::workspace_backup_plan,
        workspace::workspace_operation_get,
        workspace::workspace_operation_cancel,
        documents::collections_list,
        documents::documents_list,
        documents::document_get,
        documents::revisions_list,
        documents::revision_content_get,
        documents::edges_list,
        agents::agents_setup,
        agents::profiles_check,
        profile_backup::profile_backup_plan,
        profile_backup::profile_backup_get,
        live::attach_get,
        live::attach_retry,
        live::surfaces_set,
        support::diagnostics_copy,
        support::diagnostics_get,
        support::diagnostics_set,
        runner::runner_stop,
        runner::runner_start,
        watch::watch_open,
        watch::watch_close,
    ]
}

/// Commands that send one service request and return its `data`.
macro_rules! service_commands {
    ($kind:ident; $($name:ident($client:ident, $args:ident: $args_type:ty) -> $data:ty { $call:expr })*) => {
        $(
            #[tauri::command]
            pub(super) async fn $name(
                window: WebviewWindow,
                request: Request<'_>,
                bridge: State<'_, Bridge>,
            ) -> Result<Reading<$data>, BridgeError> {
                let send = |$client: ApiClient, $args: $args_type| async move { $call.await };
                let kind = crate::bridge::Kind::$kind;
                crate::bridge::call(&window, &request, &bridge, kind, send).await
            }
        )*
    };
}
use service_commands;

service_commands! { Read;
    status_get(client, _args: NoArgs) -> Status { client.status() }
    projects_list(client, _args: NoArgs) -> ProjectList { client.list_projects() }
    project_get(client, args: ProjectArgs) -> ProjectRecord { client.get_project(&args.project_id.0) }
    sources_list(client, args: ProjectArgs) -> SourceList { client.list_sources(&args.project_id.0) }
    source_get(client, args: SourceArgs) -> SourceRecord {
        client.get_source(&args.project_id.0, &args.source_id.0)
    }
    run_get(client, args: RunArgs) -> Snapshot { client.get_run(args.run_id) }
    run_summary_get(client, args: RunArgs) -> RunSummary { client.get_run_summary(args.run_id) }
    run_step_get(client, args: StepArgs) -> serde_json::Value { client.get_run_step(args.run_id, args.step) }
    profiles_list(client, _args: NoArgs) -> apollo_core::execution::ProfileList {
        client.list_execution_profiles()
    }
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

    #[test]
    fn workspace_needs_the_advertised_feature() {
        let mut features = BTreeMap::new();
        let code = |f: &BTreeMap<String, bool>| offered(f, "workspace").err().map(|e| e.code);
        assert_eq!(code(&features).as_deref(), Some("capability_unavailable"));
        features.insert("workspace".to_string(), false);
        assert_eq!(code(&features).as_deref(), Some("capability_unavailable"));
        features.insert("workspace".to_string(), true);
        assert_eq!(code(&features), None);
    }

    #[test]
    fn workspace_mismatch_keeps_only_the_found_reason() {
        let discovery = Discovery {
            discovery_version: 1,
            scheme: "https".into(),
            host: "127.0.0.1".into(),
            port: 1,
            profile_id: Uuid::nil(),
            instance_id: Uuid::nil(),
            tls_ca_cert_pem: String::new(),
            bearer_token: "secret-token".into(),
            protocol_version: Version { major: 1, minor: 1 },
            started_at: String::new(),
            pid: 1,
        };
        let err = |details: Value| ClientError::Api {
            code: "workspace_mismatch".into(),
            message: "mismatch".into(),
            details,
        };
        let mapped = BridgeError::from_client(
            &err(json!({ "found": "foreign", "root": "C:/private" })),
            &discovery,
        );
        assert_eq!(mapped.details, json!({ "found": "foreign" }));
        let mapped = BridgeError::from_client(&err(json!({ "found": 3 })), &discovery);
        assert_eq!(mapped.details, json!({}));
    }
}
