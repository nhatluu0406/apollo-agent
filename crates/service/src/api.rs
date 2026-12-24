use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use apollo_core::admission::{
    parse_strict_submit_json, AdmissionError, CallerContext, IdempotencyKey, SemanticSubmitPayload,
    MAX_REQUEST_BYTES,
};
use apollo_core::comparison::parse_decision_response_json_strict;
use apollo_core::execution::ExecutionReceipt;
use apollo_core::protocol::{negotiate, NegotiationError, Range, Version, PROTOCOL_RANGE};
use apollo_core::provisioning::{
    parse_strict_register_project_json, parse_strict_register_source_json, validate_opaque_id,
    ProvisioningError, SemanticRegisterProjectPayload, SemanticRegisterSourcePayload,
};
use apollo_core::runs::{RunError, MAX_CURSOR};
use apollo_core::sources::sha256_hex;
use apollo_core::wire::{
    AdmissionEnvelope, Capabilities, CapabilitiesEnvelope, Content, ContentEnvelope,
    DecisionReceiptEnvelope, ErrorBody, ErrorEnvelopeOuter, Event, GrantRevocationEnvelope, Limits,
    ProjectListEnvelope, ProjectRecordEnvelope, ProjectRegistrationEnvelope, RunState,
    RunSummaryEnvelope, RunSummaryPageEnvelope, ServiceState, ShutdownAck, ShutdownAckEnvelope,
    SnapshotEnvelope, SourceListEnvelope, SourceRecordEnvelope, SourceRegistrationEnvelope, Status,
    StatusEnvelope,
};
use apollo_core::SERVICE_VERSION;
use axum::body::{to_bytes, Body, Bytes};
use axum::extract::{DefaultBodyLimit, Path as AxumPath, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use base64::Engine as _;
use constant_time_eq::constant_time_eq;
use serde_json::json;
use tokio::sync::Notify;
use uuid::Uuid;

mod profile_routes;
mod workspace_routes;

use crate::execution::ExecutionRuntime;
use crate::runtime::{RuntimeState, ShutdownController};
use crate::store::{
    RunSummaryListFilter, StateStore, DEFAULT_RUN_SUMMARY_LIMIT, MAX_RUN_SUMMARY_LIMIT,
};

/// `Snapshot` plus the required v1.1 `execution` field (`null` for deterministic runs).
#[derive(serde::Serialize)]
struct SnapshotV11 {
    #[serde(flatten)]
    snapshot: apollo_core::wire::Snapshot,
    execution: Option<ExecutionReceipt>,
}

#[derive(serde::Serialize)]
struct SnapshotV11Envelope {
    data: SnapshotV11,
}

fn execution_negotiated(version: Version) -> bool {
    version.minor >= apollo_core::protocol::EXECUTION_MINOR
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MutationFaultKind {
    DropBeforeAdmit,
    DropAfterCommit,
}

pub struct MutationFaultControl {
    pub kind: MutationFaultKind,
    armed: AtomicBool,
    pub abort_conn: Arc<Notify>,
}

impl MutationFaultControl {
    pub fn new(kind: MutationFaultKind) -> Self {
        Self {
            kind,
            armed: AtomicBool::new(true),
            abort_conn: Arc::new(Notify::new()),
        }
    }

    pub fn arm(&self) {
        self.armed.store(true, Ordering::SeqCst);
    }

    pub fn disarm(&self) {
        self.armed.store(false, Ordering::SeqCst);
    }

    fn take_if_kind(&self, expected: MutationFaultKind) -> bool {
        self.kind == expected && self.armed.swap(false, Ordering::SeqCst)
    }
}

#[derive(Default, Clone)]
pub struct FixtureHooks {
    pub status_request_counter: Option<Arc<AtomicUsize>>,
    pub get_run_counter: Option<Arc<AtomicUsize>>,
    pub post_tasks_counter: Option<Arc<AtomicUsize>>,
    pub post_stop_counter: Option<Arc<AtomicUsize>>,
    pub post_retry_counter: Option<Arc<AtomicUsize>>,
    pub post_decision_counter: Option<Arc<AtomicUsize>>,
    pub post_shutdown_counter: Option<Arc<AtomicUsize>>,
    /// Optional path written with the shutdown request count (cross-process CLI fixtures).
    pub shutdown_counter_file: Option<std::path::PathBuf>,
    /// When set, the first shutdown handler waits on this notify before signaling the accept loop.
    pub shutdown_hold_before_signal: Option<Arc<Notify>>,
    /// Notified once the first shutdown handler is waiting on `shutdown_hold_before_signal`.
    pub shutdown_hold_entered: Option<Arc<Notify>>,
    pub mutation_fault: Option<Arc<MutationFaultControl>>,
    /// One-shot fixture hook: when positive, an SSE watch stream closes right after emitting
    /// an event with `seq >= value` (resetting the hook to 0). Not exposed over HTTP.
    pub watch_disconnect_after_seq: Option<Arc<AtomicI64>>,
    /// Range advertised by `GET /v1/status` in place of the service's own, so a current client
    /// negotiates an older minor. Request handling is unchanged.
    pub advertised_protocol_range: Option<Range>,
}

#[derive(Clone)]
pub struct ApiContext {
    pub runtime: RuntimeState,
    pub store: StateStore,
    pub data_root: std::path::PathBuf,
    pub work_notify: Arc<Notify>,
    pub fixture_hooks: FixtureHooks,
    pub execution: ExecutionRuntime,
    pub shutdown: Arc<ShutdownController>,
    pub workspaces: Arc<crate::workspace::Workspaces>,
    /// R1.0a profile backup (`contracts/v1/profile-backup.md`).
    pub backups: Arc<crate::backup::ProfileBackups>,
    /// True when a reviewed report step adapter is registered (WF1.1).
    pub reviewed_report: bool,
}

pub fn router(ctx: ApiContext) -> Router {
    profile_routes::routes(workspace_routes::routes(Router::new()))
        .route("/v1/status", get(status))
        .route("/v1/capabilities", get(capabilities))
        .route(
            "/v1/service/shutdown",
            post(shutdown_service).layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/v1/tasks",
            post(submit_task).layer(DefaultBodyLimit::disable()),
        )
        .route("/v1/execution/profiles", get(list_execution_profiles))
        .route(
            "/v1/execution/profiles/{profile_id}",
            put(put_execution_profile).layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/v1/execution/profiles/{profile_id}/probe",
            post(probe_profile).layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/v1/execution/profiles/{profile_id}/quota",
            get(read_profile_quota),
        )
        .route(
            "/v1/projects/{project_id}/destinations/{destination_id}",
            put(put_destination_approval).layer(DefaultBodyLimit::disable()),
        )
        .route("/v1/run-summaries", get(list_run_summaries))
        .route("/v1/run-summaries/{run_id}", get(get_run_summary))
        .route("/v1/runs/{run_id}", get(get_run))
        .route("/v1/runs/{run_id}/events", get(watch_run_events))
        .route("/v1/runs/{run_id}/steps/{step}", get(get_run_step))
        .route(
            "/v1/runs/{run_id}/stop",
            post(stop_run).layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/v1/runs/{run_id}/retry",
            post(retry_run).layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/v1/runs/{run_id}/decisions/{decision_id}",
            post(respond_decision).layer(DefaultBodyLimit::disable()),
        )
        .route("/v1/runs/{run_id}/artifacts/{ref_id}", get(get_artifact))
        .route("/v1/runs/{run_id}/evidence/{ref_id}", get(get_evidence))
        .route(
            "/v1/projects",
            get(list_projects)
                .post(register_project)
                .layer(DefaultBodyLimit::disable()),
        )
        .route("/v1/projects/{project_id}", get(get_project))
        .route(
            "/v1/projects/{project_id}/revoke",
            post(revoke_project).layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/v1/projects/{project_id}/sources",
            get(list_sources)
                .post(register_source)
                .layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/v1/projects/{project_id}/sources/{source_id}",
            get(get_source),
        )
        .route(
            "/v1/projects/{project_id}/sources/{source_id}/revoke",
            post(revoke_source).layer(DefaultBodyLimit::disable()),
        )
        .with_state(Arc::new(ctx))
}

async fn status(State(ctx): State<Arc<ApiContext>>, headers: HeaderMap) -> impl IntoResponse {
    match auth_and_version(&ctx, &headers, true) {
        Ok(_version) => {
            if let Some(counter) = ctx.fixture_hooks.status_request_counter.as_ref() {
                counter.fetch_add(1, Ordering::SeqCst);
            }
            let data = Status {
                profile_id: ctx.runtime.profile_id,
                instance_id: ctx.runtime.instance_id,
                service_version: SERVICE_VERSION.to_string(),
                protocol_range: ctx
                    .fixture_hooks
                    .advertised_protocol_range
                    .unwrap_or(ctx.runtime.protocol_range),
                schema_version: ctx.runtime.db_schema_version,
                started_at: ctx
                    .runtime
                    .started_at
                    .to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
                state: if ctx.runtime.is_draining() {
                    ServiceState::Draining
                } else {
                    ServiceState::Ready
                },
                extra: Default::default(),
            };
            (StatusCode::OK, Json(StatusEnvelope { data })).into_response()
        }
        Err(resp) => resp,
    }
}

async fn capabilities(State(ctx): State<Arc<ApiContext>>, headers: HeaderMap) -> impl IntoResponse {
    match auth_and_version(&ctx, &headers, true) {
        Ok(version) => {
            let mut features = std::collections::BTreeMap::new();
            features.insert("status".into(), true);
            features.insert("capabilities".into(), true);
            features.insert("tasks".into(), true);
            features.insert("runs".into(), true);
            features.insert("watch".into(), true);
            features.insert("stop".into(), true);
            features.insert("retry".into(), true);
            features.insert("projects".into(), true);
            features.insert("run_summaries".into(), true);
            // Documents contract 8.1. `document_reads` offers the read routes, which Desktop shows
            // as read-only Files (bridge contract 4.8a, WF1.2d). `documents`, which adds writes,
            // stays off until F1.3 qualifies the Desktop document intents.
            features.insert("workspace".into(), true);
            features.insert("document_reads".into(), true);
            features.insert("profile_backup".into(), true);
            if ctx.runtime.shutdown_enabled() {
                features.insert("shutdown".into(), true);
            }
            if execution_negotiated(version) {
                features.insert("execution_selection".into(), true);
                features.insert("execution_readiness".into(), true);
                if ctx.reviewed_report {
                    features.insert("reviewed_report".into(), true);
                }
            }
            let data = Capabilities {
                protocol_version: version,
                features,
                limits: Limits {
                    max_request_bytes: apollo_core::admission::MAX_REQUEST_BYTES as i64,
                    extra: Default::default(),
                },
                extra: Default::default(),
            };
            (StatusCode::OK, Json(CapabilitiesEnvelope { data })).into_response()
        }
        Err(resp) => resp,
    }
}

async fn shutdown_service(
    State(ctx): State<Arc<ApiContext>>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let _version = match auth_and_version(&ctx, &headers, true) {
        Ok(version) => version,
        Err(resp) => return resp,
    };
    // Exempt from service_draining: shutdown remains reachable while draining.
    if !ctx.runtime.shutdown_enabled() {
        return error_response(
            StatusCode::CONFLICT,
            "capability_unavailable",
            "shutdown is not available",
            json!({}),
            false,
        );
    }
    if let Some(counter) = ctx.fixture_hooks.post_shutdown_counter.as_ref() {
        let n = counter.fetch_add(1, Ordering::SeqCst) + 1;
        let path = ctx
            .fixture_hooks
            .shutdown_counter_file
            .clone()
            .unwrap_or_else(|| ctx.data_root.join("runtime").join("shutdown_counter.txt"));
        if std::fs::write(&path, n.to_string()).is_err() {
            tracing::warn!(
                code = "fixture_counter_write_failed",
                "shutdown counter write failed"
            );
        }
    }

    let body_bytes = match to_bytes(body, MAX_REQUEST_BYTES).await {
        Ok(bytes) => bytes,
        Err(_) => {
            return error_response(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                "request body exceeds max_request_bytes",
                json!({}),
                false,
            );
        }
    };
    if !body_bytes.is_empty() {
        return error_response(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "shutdown takes no request body",
            json!({}),
            false,
        );
    }

    let first = ctx.shutdown.accept_http(&ctx.runtime);
    if first {
        if let Some(hold) = ctx.fixture_hooks.shutdown_hold_before_signal.as_ref() {
            let waiting = hold.notified();
            tokio::pin!(waiting);
            if let Some(entered) = ctx.fixture_hooks.shutdown_hold_entered.as_ref() {
                entered.notify_waiters();
            }
            waiting.await;
        }
        ctx.shutdown.signal_accept_loop();
    }
    let data = ShutdownAck {
        profile_id: ctx.runtime.profile_id,
        instance_id: ctx.runtime.instance_id,
        pid: std::process::id(),
        state: ServiceState::Draining,
        already_draining: !first,
        extra: Default::default(),
    };

    if let Some(fault) = ctx.fixture_hooks.mutation_fault.as_ref() {
        if fault.take_if_kind(MutationFaultKind::DropAfterCommit) {
            fault.abort_conn.notify_waiters();
            return std::future::pending::<Response>().await;
        }
    }

    (StatusCode::OK, Json(ShutdownAckEnvelope { data })).into_response()
}

/// A reviewed report needs a runner with a step adapter (`features.reviewed_report`).
fn reviewed_report_feature(ctx: &ApiContext) -> Result<(), Response> {
    if ctx.reviewed_report {
        return Ok(());
    }
    Err(error_response(
        StatusCode::CONFLICT,
        "capability_unavailable",
        "reviewed_report is not available on this runner",
        json!({}),
        false,
    ))
}

/// The workspace must be ready (documents 3.3); admission rechecks the binding.
async fn reviewed_report_workspace(ctx: &ApiContext) -> Result<(), Response> {
    let workspaces = Arc::clone(&ctx.workspaces);
    match tokio::task::spawn_blocking(move || workspaces.check_ready_for_workflow()).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(err)) => Err(error_response(
            StatusCode::from_u16(err.http_status()).unwrap_or(StatusCode::CONFLICT),
            match err.code() {
                "workspace_busy" => "workspace_unavailable",
                code => code,
            },
            &err.message(),
            err.details(),
            false,
        )),
        Err(err) => Err(error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            &format!("workspace check join error: {err}"),
            json!({}),
            false,
        )),
    }
}

async fn submit_task(
    State(ctx): State<Arc<ApiContext>>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let version = match auth_and_version(&ctx, &headers, true) {
        Ok(version) => version,
        Err(resp) => return resp,
    };
    if ctx.runtime.is_draining() || ctx.store.is_closed() {
        return error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "service_draining",
            "service draining",
            json!({}),
            false,
        );
    }
    if let Some(counter) = ctx.fixture_hooks.post_tasks_counter.as_ref() {
        counter.fetch_add(1, Ordering::SeqCst);
    }
    if let Some(fault) = ctx.fixture_hooks.mutation_fault.as_ref() {
        if fault.take_if_kind(MutationFaultKind::DropBeforeAdmit) {
            fault.abort_conn.notify_waiters();
            return std::future::pending::<Response>().await;
        }
    }

    let idempotency_key = match extract_idempotency_key(&headers) {
        Ok(key) => key,
        Err(resp) => return resp,
    };

    let body_bytes = match to_bytes(body, MAX_REQUEST_BYTES).await {
        Ok(bytes) => bytes,
        Err(_) => {
            return error_response(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                "request body exceeds max_request_bytes",
                json!({}),
                false,
            );
        }
    };

    let (submit, selection, workflow) = if execution_negotiated(version) {
        match apollo_core::workflows::parse_strict_submit_workflow(&body_bytes) {
            Ok(parsed) => parsed,
            Err(err) => return admission_error_response(err),
        }
    } else {
        match parse_strict_submit_json(&body_bytes) {
            Ok(submit) => (submit, None, None),
            Err(err) => return admission_error_response(err),
        }
    };
    let semantic_payload =
        match SemanticSubmitPayload::from_submit_with_workflow(&submit, selection, workflow) {
            Ok(payload) => payload,
            Err(err) => return admission_error_response(err),
        };
    if let Some(selection) = semantic_payload.reviewed_report() {
        if let Err(resp) = reviewed_report_feature(&ctx) {
            return resp;
        }
        if let Err(err) = crate::workspace::docs::validate_doc_path(&selection.report.path) {
            return error_response(
                StatusCode::from_u16(err.http_status()).unwrap_or(StatusCode::BAD_REQUEST),
                err.code(),
                &err.message(),
                err.details(),
                false,
            );
        }
        if selection
            .report
            .slug
            .as_deref()
            .is_some_and(|s| !crate::workspace::markdown::is_slug(s))
        {
            return error_response(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                "invalid report slug",
                json!({}),
                false,
            );
        }
        if let Err(resp) = reviewed_report_workspace(&ctx).await {
            return resp;
        }
    }

    let caller = CallerContext {
        profile_id: ctx.runtime.profile_id,
        can_read_history: true,
    };
    let store = ctx.store.clone();
    let result = tokio::task::spawn_blocking(move || {
        store.admit_task(caller, &idempotency_key, &semantic_payload)
    })
    .await;

    let admission = match result {
        Ok(Ok(admission)) => admission,
        Ok(Err(err)) => return admission_error_response(err),
        Err(err) => {
            return error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal_error",
                &format!("admission task join error: {err}"),
                json!({}),
                false,
            );
        }
    };

    if !admission.replayed {
        ctx.work_notify.notify_one();
    }

    if let Some(fault) = ctx.fixture_hooks.mutation_fault.as_ref() {
        if fault.take_if_kind(MutationFaultKind::DropAfterCommit) {
            fault.abort_conn.notify_waiters();
            return std::future::pending::<Response>().await;
        }
    }

    (StatusCode::OK, Json(AdmissionEnvelope { data: admission })).into_response()
}

fn collect_query_param_values(query: Option<&str>, key: &str) -> Vec<String> {
    let Some(raw) = query else {
        return Vec::new();
    };
    url::form_urlencoded::parse(raw.as_bytes())
        .filter(|(k, _)| k == key)
        .map(|(_, v)| v.into_owned())
        .collect()
}

struct ParsedListRunSummariesQuery {
    task_id: Option<Uuid>,
    pending_decisions: bool,
    terminal_only: bool,
    limit: i64,
    cursor: Option<String>,
}

fn first_query_value(query: Option<&str>, key: &str) -> Option<String> {
    collect_query_param_values(query, key).into_iter().next()
}

fn invalid_list_query(message: &str) -> Response {
    error_response(
        StatusCode::BAD_REQUEST,
        "invalid_request",
        message,
        json!({}),
        false,
    )
}

fn parse_bool_query(value: &str, name: &str) -> Result<bool, Response> {
    match value.trim() {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err(invalid_list_query(&format!("invalid {name}"))),
    }
}

fn parse_list_run_summaries_query(
    query: Option<&str>,
) -> Result<ParsedListRunSummariesQuery, Response> {
    let limit = match first_query_value(query, "limit") {
        Some(raw) => raw
            .parse::<i64>()
            .map_err(|_| invalid_list_query("invalid limit"))?,
        None => DEFAULT_RUN_SUMMARY_LIMIT,
    };
    if !(1..=MAX_RUN_SUMMARY_LIMIT).contains(&limit) {
        return Err(invalid_list_query(&format!(
            "limit must be between 1 and {MAX_RUN_SUMMARY_LIMIT}"
        )));
    }
    let pending_decisions = match first_query_value(query, "pending_decisions") {
        Some(raw) => parse_bool_query(&raw, "pending_decisions")?,
        None => false,
    };
    let terminal_only = match first_query_value(query, "terminal_only") {
        Some(raw) => parse_bool_query(&raw, "terminal_only")?,
        None => false,
    };
    let task_id = match first_query_value(query, "task_id") {
        Some(raw) => {
            Some(Uuid::parse_str(raw.trim()).map_err(|_| invalid_list_query("invalid task_id"))?)
        }
        None => None,
    };
    let cursor = first_query_value(query, "cursor");
    Ok(ParsedListRunSummariesQuery {
        task_id,
        pending_decisions,
        terminal_only,
        limit,
        cursor,
    })
}

fn parse_state_filters(raw: &[String]) -> Result<Vec<RunState>, Response> {
    let mut out = Vec::new();
    for entry in raw {
        for part in entry.split(',') {
            let token = part.trim();
            if token.is_empty() {
                return Err(invalid_list_query("invalid run state filter"));
            }
            match RunState::parse(token) {
                Some(state) => out.push(state),
                None => {
                    return Err(error_response(
                        StatusCode::BAD_REQUEST,
                        "invalid_request",
                        &format!("invalid run state filter: {token}"),
                        json!({}),
                        false,
                    ));
                }
            }
        }
    }
    Ok(out)
}

async fn list_run_summaries(
    State(ctx): State<Arc<ApiContext>>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    let _version = match auth_and_version(&ctx, &headers, true) {
        Ok(version) => version,
        Err(resp) => return resp,
    };
    if ctx.runtime.is_draining() || ctx.store.is_closed() {
        return error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "service_draining",
            "service draining",
            json!({}),
            false,
        );
    }
    let parsed = match parse_list_run_summaries_query(uri.query()) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let state_raw = collect_query_param_values(uri.query(), "state");
    let states = match parse_state_filters(&state_raw) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let filter = RunSummaryListFilter {
        states,
        task_id: parsed.task_id,
        pending_decisions: parsed.pending_decisions,
        terminal_only: parsed.terminal_only,
        limit: parsed.limit,
        cursor: parsed.cursor,
    };
    let caller = CallerContext {
        profile_id: ctx.runtime.profile_id,
        can_read_history: true,
    };
    let store = ctx.store.clone();
    match tokio::task::spawn_blocking(move || store.list_run_summaries(caller, filter)).await {
        Ok(Ok(data)) => (StatusCode::OK, Json(RunSummaryPageEnvelope { data })).into_response(),
        Ok(Err(err)) => run_error_response(err),
        Err(err) => error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            &format!("list_run_summaries join error: {err}"),
            json!({}),
            false,
        ),
    }
}

async fn get_run_summary(
    State(ctx): State<Arc<ApiContext>>,
    headers: HeaderMap,
    AxumPath(run_id_raw): AxumPath<String>,
) -> Response {
    let _version = match auth_and_version(&ctx, &headers, true) {
        Ok(version) => version,
        Err(resp) => return resp,
    };
    let run_id = match parse_run_id_param(&run_id_raw) {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    if ctx.runtime.is_draining() || ctx.store.is_closed() {
        return error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "service_draining",
            "service draining",
            json!({}),
            false,
        );
    }
    let caller = CallerContext {
        profile_id: ctx.runtime.profile_id,
        can_read_history: true,
    };
    let store = ctx.store.clone();
    match tokio::task::spawn_blocking(move || store.get_run_summary(caller, run_id)).await {
        Ok(Ok(data)) => (StatusCode::OK, Json(RunSummaryEnvelope { data })).into_response(),
        Ok(Err(err)) => run_error_response(err),
        Err(err) => error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            &format!("get_run_summary join error: {err}"),
            json!({}),
            false,
        ),
    }
}

/// `GET /v1/runs/{run_id}/steps/{step}`: one reviewed report step's `ExecutionReceipt`.
async fn get_run_step(
    State(ctx): State<Arc<ApiContext>>,
    headers: HeaderMap,
    AxumPath((run_id_raw, step_raw)): AxumPath<(String, String)>,
) -> Response {
    let version = match auth_and_version(&ctx, &headers, true) {
        Ok(version) => version,
        Err(resp) => return resp,
    };
    if !execution_negotiated(version) {
        return error_response(
            StatusCode::NOT_FOUND,
            "not_found",
            "step receipts require protocol 1.1",
            json!({}),
            false,
        );
    }
    let run_id = match parse_run_id_param(&run_id_raw) {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    let Some(step) = apollo_core::workflows::StepName::parse(&step_raw) else {
        return error_response(
            StatusCode::NOT_FOUND,
            "not_found",
            "unknown step",
            json!({}),
            false,
        );
    };
    let caller = CallerContext {
        profile_id: ctx.runtime.profile_id,
        can_read_history: true,
    };
    let store = ctx.store.clone();
    match tokio::task::spawn_blocking(move || store.wf_step_receipt(caller, run_id, step)).await {
        Ok(Ok(Some(receipt))) => (StatusCode::OK, Json(json!({ "data": receipt }))).into_response(),
        Ok(Ok(None)) => error_response(
            StatusCode::NOT_FOUND,
            "not_found",
            "the step has not been dispatched",
            json!({}),
            false,
        ),
        Ok(Err(err)) => run_error_response(err),
        Err(err) => error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            &format!("step receipt task join error: {err}"),
            json!({}),
            false,
        ),
    }
}

async fn get_run(
    State(ctx): State<Arc<ApiContext>>,
    headers: HeaderMap,
    AxumPath(run_id_raw): AxumPath<String>,
) -> Response {
    let version = match auth_and_version(&ctx, &headers, true) {
        Ok(version) => version,
        Err(resp) => return resp,
    };
    let run_id = match parse_run_id_param(&run_id_raw) {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    if ctx.runtime.is_draining() || ctx.store.is_closed() {
        return error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "service_draining",
            "service draining",
            json!({}),
            false,
        );
    }
    if let Some(counter) = ctx.fixture_hooks.get_run_counter.as_ref() {
        counter.fetch_add(1, Ordering::SeqCst);
    }

    let caller = CallerContext {
        profile_id: ctx.runtime.profile_id,
        can_read_history: true,
    };
    let store = ctx.store.clone();
    if execution_negotiated(version) {
        let result = tokio::task::spawn_blocking(move || {
            store.get_run_snapshot_with_execution(caller, run_id)
        })
        .await;
        return match result {
            Ok(Ok((snapshot, execution))) => (
                StatusCode::OK,
                Json(SnapshotV11Envelope {
                    data: SnapshotV11 {
                        snapshot,
                        execution,
                    },
                }),
            )
                .into_response(),
            Ok(Err(err)) => run_error_response(err),
            Err(err) => error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal_error",
                &format!("snapshot task join error: {err}"),
                json!({}),
                false,
            ),
        };
    }
    let result = tokio::task::spawn_blocking(move || store.get_run_snapshot(caller, run_id)).await;
    match result {
        Ok(Ok(snapshot)) => {
            (StatusCode::OK, Json(SnapshotEnvelope { data: snapshot })).into_response()
        }
        Ok(Err(err)) => run_error_response(err),
        Err(err) => error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            &format!("snapshot task join error: {err}"),
            json!({}),
            false,
        ),
    }
}

async fn stop_run(
    State(ctx): State<Arc<ApiContext>>,
    headers: HeaderMap,
    AxumPath(run_id_raw): AxumPath<String>,
    body: Body,
) -> Response {
    let version = match auth_and_version(&ctx, &headers, true) {
        Ok(version) => version,
        Err(resp) => return resp,
    };
    let run_id = match parse_run_id_param(&run_id_raw) {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    if ctx.runtime.is_draining() || ctx.store.is_closed() {
        return error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "service_draining",
            "service draining",
            json!({}),
            false,
        );
    }
    if let Some(counter) = ctx.fixture_hooks.post_stop_counter.as_ref() {
        counter.fetch_add(1, Ordering::SeqCst);
    }
    if let Some(fault) = ctx.fixture_hooks.mutation_fault.as_ref() {
        if fault.take_if_kind(MutationFaultKind::DropBeforeAdmit) {
            fault.abort_conn.notify_waiters();
            return std::future::pending::<Response>().await;
        }
    }

    let body_bytes = match to_bytes(body, MAX_REQUEST_BYTES).await {
        Ok(bytes) => bytes,
        Err(_) => {
            return error_response(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                "request body exceeds max_request_bytes",
                json!({}),
                false,
            );
        }
    };
    if !body_bytes.is_empty() {
        return error_response(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "stop takes no request body",
            json!({}),
            false,
        );
    }

    let caller = CallerContext {
        profile_id: ctx.runtime.profile_id,
        can_read_history: true,
    };
    let store = ctx.store.clone();
    let with_receipt = execution_negotiated(version);
    let result =
        tokio::task::spawn_blocking(move || store.stop_run_with_receipt(caller, run_id)).await;
    let (snapshot, execution) = match result {
        Ok(Ok(pair)) => pair,
        Ok(Err(err)) => {
            if with_receipt && matches!(&err, RunError::AlreadyTerminal(_)) {
                return already_terminal_with_receipt(&ctx, run_id).await;
            }
            return run_error_response(err);
        }
        Err(err) => {
            return error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal_error",
                &format!("stop task join error: {err}"),
                json!({}),
                false,
            );
        }
    };
    ctx.work_notify.notify_waiters();

    if let Some(fault) = ctx.fixture_hooks.mutation_fault.as_ref() {
        if fault.take_if_kind(MutationFaultKind::DropAfterCommit) {
            fault.abort_conn.notify_waiters();
            return std::future::pending::<Response>().await;
        }
    }

    if with_receipt {
        return (
            StatusCode::OK,
            Json(SnapshotV11Envelope {
                data: SnapshotV11 {
                    snapshot,
                    execution,
                },
            }),
        )
            .into_response();
    }
    (StatusCode::OK, Json(SnapshotEnvelope { data: snapshot })).into_response()
}

async fn probe_profile(
    State(ctx): State<Arc<ApiContext>>,
    headers: HeaderMap,
    AxumPath(profile_id): AxumPath<String>,
    body: Body,
) -> Response {
    let version = match auth_and_version(&ctx, &headers, true) {
        Ok(version) => version,
        Err(resp) => return resp,
    };
    if !execution_negotiated(version) {
        return error_response(
            StatusCode::CONFLICT,
            "capability_unavailable",
            "execution readiness requires protocol 1.1",
            json!({}),
            false,
        );
    }
    if ctx.runtime.is_draining() || ctx.store.is_closed() {
        return error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "service_draining",
            "service draining",
            json!({}),
            false,
        );
    }
    if validate_opaque_id("profile_id", &profile_id).is_err() {
        return error_response(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "invalid profile_id",
            json!({}),
            false,
        );
    }
    match to_bytes(body, MAX_REQUEST_BYTES).await {
        Ok(bytes) if bytes.is_empty() => {}
        _ => {
            return error_response(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                "probe takes no request body",
                json!({}),
                false,
            )
        }
    }
    let store = ctx.store.clone();
    let execution = ctx.execution.clone();
    let data_root = ctx.data_root.clone();
    let result = tokio::task::spawn_blocking(move || {
        execution.probe_profile(&store, &data_root, &profile_id)
    })
    .await;
    match result {
        Ok(Ok(status)) => (
            StatusCode::OK,
            Json(apollo_core::execution::ProfileStatusEnvelope { data: status }),
        )
            .into_response(),
        Ok(Err(err)) => run_error_response(err),
        Err(err) => error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            &format!("probe task join error: {err}"),
            json!({}),
            false,
        ),
    }
}

/// `GET /v1/execution/profiles/{profile_id}/quota` (X1.5a): one advisory, redacted read.
async fn read_profile_quota(
    State(ctx): State<Arc<ApiContext>>,
    headers: HeaderMap,
    AxumPath(profile_id): AxumPath<String>,
) -> Response {
    let version = match auth_and_version(&ctx, &headers, true) {
        Ok(version) => version,
        Err(resp) => return resp,
    };
    if !execution_negotiated(version) {
        return error_response(
            StatusCode::CONFLICT,
            "capability_unavailable",
            "quota observations require protocol 1.1",
            json!({}),
            false,
        );
    }
    if ctx.runtime.is_draining() || ctx.store.is_closed() {
        return error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "service_draining",
            "service draining",
            json!({}),
            false,
        );
    }
    if validate_opaque_id("profile_id", &profile_id).is_err() {
        return error_response(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "invalid profile_id",
            json!({}),
            false,
        );
    }
    let store = ctx.store.clone();
    let execution = ctx.execution.clone();
    let result =
        tokio::task::spawn_blocking(move || execution.read_quota(&store, &profile_id)).await;
    match result {
        Ok(Ok(observation)) => {
            (StatusCode::OK, Json(json!({ "data": observation }))).into_response()
        }
        Ok(Err(err)) => run_error_response(err),
        Err(err) => error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            &format!("quota task join error: {err}"),
            json!({}),
            false,
        ),
    }
}

/// Shared preamble for 1.1 operator mutations: auth, version, draining and a bounded body.
async fn execution_admin_body(
    ctx: &ApiContext,
    headers: &HeaderMap,
    body: Body,
) -> Result<Bytes, Response> {
    let version = auth_and_version(ctx, headers, true)?;
    if !execution_negotiated(version) {
        return Err(error_response(
            StatusCode::CONFLICT,
            "capability_unavailable",
            "execution administration requires protocol 1.1",
            json!({}),
            false,
        ));
    }
    if ctx.runtime.is_draining() || ctx.store.is_closed() {
        return Err(error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "service_draining",
            "service draining",
            json!({}),
            false,
        ));
    }
    to_bytes(body, MAX_REQUEST_BYTES).await.map_err(|_| {
        error_response(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "request body exceeds max_request_bytes",
            json!({}),
            false,
        )
    })
}

fn invalid_request(message: &str) -> Response {
    error_response(
        StatusCode::BAD_REQUEST,
        "invalid_request",
        message,
        json!({}),
        false,
    )
}

fn profile_wire(
    store: &StateStore,
    record: crate::execution::ProfileRecord,
) -> Result<apollo_core::execution::ExecutionProfile, RunError> {
    let credential_configured = match &record.connection_id {
        Some(id) => store
            .exec_get_connection(id)?
            .is_some_and(|c| c.credential_configured),
        None => false,
    };
    Ok(apollo_core::execution::ExecutionProfile {
        profile_id: record.profile_id,
        profile_revision: record.profile_revision,
        display_name: record.display_name,
        role_label: record.role_label,
        adapter_kind: record.adapter_kind,
        destination_id: record.destination_id,
        connection_id: record.connection_id,
        requested_model: record.requested_model,
        credential_configured,
        budget_scope: record.budget_scope,
        tool_policy: record.tool_policy,
        bounds: record.bounds,
        enabled: record.enabled,
    })
}

fn profile_unchanged(
    current: &crate::execution::ProfileRecord,
    input: &crate::store::exec::ProfileInput,
) -> bool {
    let expected_scope = input.budget_scope.clone().or_else(|| {
        input
            .connection_id
            .is_none()
            .then(|| input.adapter_kind.cli_budget_scope().map(str::to_string))
            .flatten()
    });
    current.adapter_kind == input.adapter_kind
        && current.display_name == input.display_name
        && current.role_label == input.role_label
        && current.connection_id == input.connection_id
        && current.requested_model == input.requested_model
        && current.bounds == input.bounds
        && current.enabled == input.enabled
        && expected_scope.is_none_or(|scope| scope == current.budget_scope)
}

/// `GET /v1/execution/profiles` (1.1, contract 1.3a): active revisions and readiness freshness.
async fn list_execution_profiles(
    State(ctx): State<Arc<ApiContext>>,
    headers: HeaderMap,
) -> Response {
    let version = match auth_and_version(&ctx, &headers, true) {
        Ok(version) => version,
        Err(resp) => return resp,
    };
    if !execution_negotiated(version) {
        return error_response(
            StatusCode::CONFLICT,
            "capability_unavailable",
            "the profile list requires protocol 1.1",
            json!({}),
            false,
        );
    }
    if ctx.runtime.is_draining() || ctx.store.is_closed() {
        return error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "service_draining",
            "service draining",
            json!({}),
            false,
        );
    }
    let store = ctx.store.clone();
    let result = tokio::task::spawn_blocking(move || {
        let rows = store.exec_list_profiles(apollo_core::execution::PROFILE_LIST_MAX)?;
        let mut items = Vec::with_capacity(rows.len());
        for (record, readiness_state, blocked) in rows {
            items.push(apollo_core::execution::ProfileListItem {
                profile: profile_wire(&store, record)?,
                readiness_state,
                blocked: blocked.map(str::to_string),
            });
        }
        Ok::<_, RunError>(apollo_core::execution::ProfileList { items })
    })
    .await;
    match result {
        Ok(Ok(data)) => (
            StatusCode::OK,
            Json(apollo_core::execution::ProfileListEnvelope { data }),
        )
            .into_response(),
        Ok(Err(err)) => run_error_response(err),
        Err(err) => error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            &format!("profile list task join error: {err}"),
            json!({}),
            false,
        ),
    }
}

async fn put_execution_profile(
    State(ctx): State<Arc<ApiContext>>,
    headers: HeaderMap,
    AxumPath(profile_id): AxumPath<String>,
    body: Body,
) -> Response {
    let bytes = match execution_admin_body(&ctx, &headers, body).await {
        Ok(bytes) => bytes,
        Err(resp) => return resp,
    };
    if validate_opaque_id("profile_id", &profile_id).is_err() {
        return invalid_request("invalid profile_id");
    }
    let req = match apollo_core::execution::parse_strict_put_profile_json(&bytes) {
        Ok(req) => req,
        Err(message) => return invalid_request(&message),
    };
    let input = crate::store::exec::ProfileInput {
        display_name: req.display_name.unwrap_or_else(|| profile_id.clone()),
        role_label: req.role_label.unwrap_or_else(|| "general".to_string()),
        adapter_kind: req.adapter_kind,
        connection_id: req.connection_id,
        requested_model: req.requested_model,
        budget_scope: req.budget_scope,
        bounds: req.bounds.unwrap_or_default(),
        enabled: req.enabled.unwrap_or(true),
        profile_id,
    };
    let store = ctx.store.clone();
    let result = tokio::task::spawn_blocking(move || {
        // Re-putting the active revision unchanged is idempotent and keeps its revision.
        if let Some(current) = store.exec_get_profile(&input.profile_id, None)? {
            if profile_unchanged(&current, &input) {
                return profile_wire(&store, current);
            }
        }
        let record = store.exec_put_profile(&input)?;
        profile_wire(&store, record)
    })
    .await;
    match result {
        Ok(Ok(data)) => (
            StatusCode::OK,
            Json(apollo_core::execution::ExecutionProfileEnvelope { data }),
        )
            .into_response(),
        Ok(Err(err)) => run_error_response(err),
        Err(err) => error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            &format!("profile task join error: {err}"),
            json!({}),
            false,
        ),
    }
}

async fn put_destination_approval(
    State(ctx): State<Arc<ApiContext>>,
    headers: HeaderMap,
    AxumPath((project_id, destination_id)): AxumPath<(String, String)>,
    body: Body,
) -> Response {
    let bytes = match execution_admin_body(&ctx, &headers, body).await {
        Ok(bytes) => bytes,
        Err(resp) => return resp,
    };
    if let Err(err) = validate_opaque_id("project_id", &project_id) {
        return provisioning_error_response(err);
    }
    if !apollo_core::execution::is_canonical_destination(&destination_id) {
        return invalid_request("unknown destination_id");
    }
    let req = match apollo_core::execution::parse_strict_put_destination_json(&bytes) {
        Ok(req) => req,
        Err(message) => return invalid_request(&message),
    };
    let caller = CallerContext {
        profile_id: ctx.runtime.profile_id,
        can_read_history: true,
    };
    let store = ctx.store.clone();
    let result = tokio::task::spawn_blocking(move || {
        if let Err(err) = store.get_project(caller, &project_id) {
            return provisioning_error_response(err);
        }
        match store.exec_set_destination_approval(
            &project_id,
            &destination_id,
            req.approved,
            req.data_controls_note.as_deref(),
        ) {
            Ok(record) => (
                StatusCode::OK,
                Json(apollo_core::execution::DestinationApprovalEnvelope {
                    data: apollo_core::execution::DestinationApproval {
                        project_id: record.project_id,
                        destination_id: record.destination_id,
                        approved: record.approved,
                        approved_revision: record.approved_revision,
                        updated_at: record.updated_at,
                        data_controls_note: record.data_controls_note,
                    },
                }),
            )
                .into_response(),
            Err(err) => run_error_response(err),
        }
    })
    .await;
    result.unwrap_or_else(|err| {
        error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            &format!("destination task join error: {err}"),
            json!({}),
            false,
        )
    })
}

async fn retry_run(
    State(ctx): State<Arc<ApiContext>>,
    headers: HeaderMap,
    AxumPath(run_id_raw): AxumPath<String>,
    body: Body,
) -> Response {
    let version = match auth_and_version(&ctx, &headers, true) {
        Ok(version) => version,
        Err(resp) => return resp,
    };
    let run_id = match parse_run_id_param(&run_id_raw) {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    if ctx.runtime.is_draining() || ctx.store.is_closed() {
        return error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "service_draining",
            "service draining",
            json!({}),
            false,
        );
    }
    if let Some(counter) = ctx.fixture_hooks.post_retry_counter.as_ref() {
        counter.fetch_add(1, Ordering::SeqCst);
    }
    if let Some(fault) = ctx.fixture_hooks.mutation_fault.as_ref() {
        if fault.take_if_kind(MutationFaultKind::DropBeforeAdmit) {
            fault.abort_conn.notify_waiters();
            return std::future::pending::<Response>().await;
        }
    }

    let idempotency_key = match extract_idempotency_key(&headers) {
        Ok(key) => key,
        Err(resp) => return resp,
    };

    let body_bytes = match to_bytes(body, MAX_REQUEST_BYTES).await {
        Ok(bytes) => bytes,
        Err(_) => {
            return error_response(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                "request body exceeds max_request_bytes",
                json!({}),
                false,
            );
        }
    };
    if !body_bytes.is_empty() {
        return error_response(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "retry takes no request body",
            json!({}),
            false,
        );
    }

    // A reviewed report retry needs the same feature and workspace as its submit.
    let store = ctx.store.clone();
    let workflow = tokio::task::spawn_blocking(move || store.wf_context(run_id)).await;
    if matches!(workflow, Ok(Ok(Some(_)))) {
        if let Err(resp) = reviewed_report_feature(&ctx) {
            return resp;
        }
        if let Err(resp) = reviewed_report_workspace(&ctx).await {
            return resp;
        }
    }

    let caller = CallerContext {
        profile_id: ctx.runtime.profile_id,
        can_read_history: true,
    };
    let store = ctx.store.clone();
    let adapters = ctx.execution.adapters.clone();
    let execution_enabled = execution_negotiated(version);
    let result = tokio::task::spawn_blocking(move || {
        // A held effect this service can now prove absent no longer blocks the retry.
        let _ = store.exec_reconcile_unresolved(&adapters, Some(run_id));
        store.retry_run_with_protocol(caller, run_id, &idempotency_key, execution_enabled)
    })
    .await;
    let admission = match result {
        Ok(Ok(admission)) => admission,
        Ok(Err(err)) => {
            if execution_enabled && matches!(&err, RunError::AlreadyTerminal(_)) {
                return already_terminal_with_receipt(&ctx, run_id).await;
            }
            return run_error_response(err);
        }
        Err(err) => {
            return error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal_error",
                &format!("retry task join error: {err}"),
                json!({}),
                false,
            );
        }
    };

    if !admission.replayed {
        ctx.work_notify.notify_one();
    }

    if let Some(fault) = ctx.fixture_hooks.mutation_fault.as_ref() {
        if fault.take_if_kind(MutationFaultKind::DropAfterCommit) {
            fault.abort_conn.notify_waiters();
            return std::future::pending::<Response>().await;
        }
    }

    (StatusCode::OK, Json(AdmissionEnvelope { data: admission })).into_response()
}

async fn respond_decision(
    State(ctx): State<Arc<ApiContext>>,
    headers: HeaderMap,
    AxumPath((run_id_raw, decision_id_raw)): AxumPath<(String, String)>,
    body: Body,
) -> Response {
    if let Err(resp) = auth_and_version(&ctx, &headers, true) {
        return resp;
    }
    let run_id = match parse_run_id_param(&run_id_raw) {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    let decision_id = match Uuid::parse_str(&decision_id_raw) {
        Ok(id) => id,
        Err(_) => {
            return error_response(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                "invalid decision_id UUID",
                json!({}),
                false,
            );
        }
    };
    if ctx.runtime.is_draining() || ctx.store.is_closed() {
        return error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "service_draining",
            "service draining",
            json!({}),
            false,
        );
    }
    if let Some(counter) = ctx.fixture_hooks.post_decision_counter.as_ref() {
        counter.fetch_add(1, Ordering::SeqCst);
    }
    if let Some(fault) = ctx.fixture_hooks.mutation_fault.as_ref() {
        if fault.take_if_kind(MutationFaultKind::DropBeforeAdmit) {
            fault.abort_conn.notify_waiters();
            return std::future::pending::<Response>().await;
        }
    }

    let body_bytes = match to_bytes(body, MAX_REQUEST_BYTES).await {
        Ok(bytes) => bytes,
        Err(_) => {
            return error_response(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                "request body exceeds max_request_bytes",
                json!({}),
                false,
            );
        }
    };
    let parsed = match parse_decision_response_json_strict(&body_bytes) {
        Ok(r) => r,
        Err(err) => return run_error_response(err),
    };

    let caller = CallerContext {
        profile_id: ctx.runtime.profile_id,
        can_read_history: true,
    };
    let store = ctx.store.clone();
    let result = tokio::task::spawn_blocking(move || {
        store.respond_to_decision(caller, run_id, decision_id, &parsed)
    })
    .await;

    let (receipt, should_resume) = match result {
        Ok(Ok(res)) => res,
        Ok(Err(err)) => return run_error_response(err),
        Err(err) => {
            return error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal_error",
                &format!("decision task join error: {err}"),
                json!({}),
                false,
            );
        }
    };

    if should_resume {
        ctx.work_notify.notify_one();
    }

    if let Some(fault) = ctx.fixture_hooks.mutation_fault.as_ref() {
        if fault.take_if_kind(MutationFaultKind::DropAfterCommit) {
            fault.abort_conn.notify_waiters();
            return std::future::pending::<Response>().await;
        }
    }

    (
        StatusCode::OK,
        Json(DecisionReceiptEnvelope { data: receipt }),
    )
        .into_response()
}

async fn get_artifact(
    State(ctx): State<Arc<ApiContext>>,
    headers: HeaderMap,
    AxumPath((run_id_raw, ref_id_raw)): AxumPath<(String, String)>,
) -> Response {
    serve_content_ref(ctx, headers, run_id_raw, ref_id_raw, true).await
}

async fn get_evidence(
    State(ctx): State<Arc<ApiContext>>,
    headers: HeaderMap,
    AxumPath((run_id_raw, ref_id_raw)): AxumPath<(String, String)>,
) -> Response {
    serve_content_ref(ctx, headers, run_id_raw, ref_id_raw, false).await
}

async fn serve_content_ref(
    ctx: Arc<ApiContext>,
    headers: HeaderMap,
    run_id_raw: String,
    ref_id_raw: String,
    is_artifact: bool,
) -> Response {
    if let Err(resp) = auth_and_version(&ctx, &headers, true) {
        return resp;
    }
    let run_id = match parse_run_id_param(&run_id_raw) {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    let ref_id = match Uuid::parse_str(&ref_id_raw) {
        Ok(id) => id,
        Err(_) => {
            return error_response(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                "invalid ref_id UUID",
                json!({}),
                false,
            );
        }
    };
    if ctx.runtime.is_draining() || ctx.store.is_closed() {
        return error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "service_draining",
            "service draining",
            json!({}),
            false,
        );
    }

    let caller = CallerContext {
        profile_id: ctx.runtime.profile_id,
        can_read_history: true,
    };
    let store = ctx.store.clone();
    let data_root = ctx.data_root.clone();
    let result = tokio::task::spawn_blocking(move || {
        let rec = if is_artifact {
            store.get_authorized_artifact(caller, run_id, ref_id)?
        } else {
            store.get_authorized_evidence(caller, run_id, ref_id)?
        };
        let bytes = crate::sources::read_retained_blob(&data_root, &rec.storage_rel_path).map_err(
            |_| {
                RunError::EvidenceUnavailable(format!(
                    "retained content unavailable for {run_id}/{ref_id}"
                ))
            },
        )?;
        if sha256_hex(&bytes) != rec.sha256 {
            return Err(RunError::EvidenceUnavailable(format!(
                "retained content digest mismatch for {run_id}/{ref_id}"
            )));
        }
        let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);
        Ok(Content {
            run_id: rec.run_id,
            ref_id: rec.ref_id,
            sha256: rec.sha256,
            media_type: rec.media_type,
            encoding: "base64".into(),
            bytes: encoded,
        })
    })
    .await;

    match result {
        Ok(Ok(content)) => {
            (StatusCode::OK, Json(ContentEnvelope { data: content })).into_response()
        }
        Ok(Err(err)) => run_error_response(err),
        Err(err) => error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            &format!("content read task join error: {err}"),
            json!({}),
            false,
        ),
    }
}

async fn watch_run_events(
    State(ctx): State<Arc<ApiContext>>,
    headers: HeaderMap,
    AxumPath(run_id_raw): AxumPath<String>,
    uri: Uri,
) -> Response {
    if let Err(resp) = auth_and_version(&ctx, &headers, true) {
        return resp;
    }
    let run_id = match parse_run_id_param(&run_id_raw) {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    let after = match parse_after_query(uri.query()) {
        Ok(cursor) => cursor,
        Err(resp) => return resp,
    };
    if ctx.runtime.is_draining() || ctx.store.is_closed() {
        return error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "service_draining",
            "service draining",
            json!({}),
            false,
        );
    }

    let caller = CallerContext {
        profile_id: ctx.runtime.profile_id,
        can_read_history: true,
    };
    let store = ctx.store.clone();
    let initial =
        tokio::task::spawn_blocking(move || store.read_events_after(caller, run_id, after)).await;
    let initial_batch = match initial {
        Ok(Ok(batch)) => batch,
        Ok(Err(err)) => return run_error_response(err),
        Err(err) => {
            return error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal_error",
                &format!("watch admission task join error: {err}"),
                json!({}),
                false,
            );
        }
    };

    let (tx, rx) = tokio::sync::mpsc::channel::<Bytes>(64);
    let stream_ctx = Arc::clone(&ctx);
    tokio::spawn(async move {
        let mut last_emitted = after;
        let mut batch = initial_batch;
        let event_notify = stream_ctx.store.event_notify();
        let drain_notify = stream_ctx.runtime.drain_notify();

        loop {
            for event in &batch.events {
                if event.seq <= last_emitted {
                    continue;
                }
                let frame = format_sse_event(event);
                if tx.send(Bytes::from(frame)).await.is_err() {
                    return;
                }
                last_emitted = event.seq;

                if let Some(hook) = stream_ctx.fixture_hooks.watch_disconnect_after_seq.as_ref() {
                    let target = hook.load(Ordering::SeqCst);
                    if target > 0
                        && last_emitted >= target
                        && hook
                            .compare_exchange(target, 0, Ordering::SeqCst, Ordering::SeqCst)
                            .is_ok()
                    {
                        return;
                    }
                }
            }

            if batch.state.is_terminal() && last_emitted >= batch.cursor_seq {
                return;
            }
            if stream_ctx.runtime.is_draining() || stream_ctx.store.is_closed() {
                return;
            }

            let notified = event_notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();

            let drained = drain_notify.notified();
            tokio::pin!(drained);
            drained.as_mut().enable();

            // Re-check durable rows after arming notifications so no commit is missed.
            let store = stream_ctx.store.clone();
            let poll_res = tokio::task::spawn_blocking(move || {
                store.read_events_after(caller, run_id, last_emitted)
            })
            .await;
            match poll_res {
                Ok(Ok(next_batch)) => {
                    if !next_batch.events.is_empty()
                        || (next_batch.state.is_terminal() && last_emitted >= next_batch.cursor_seq)
                    {
                        batch = next_batch;
                        continue;
                    }
                }
                Ok(Err(_)) | Err(_) => {
                    // Includes cursor_expired (retention invalidated open stream) and service_draining.
                    return;
                }
            }

            if stream_ctx.runtime.is_draining() || stream_ctx.store.is_closed() {
                return;
            }

            tokio::select! {
                _ = &mut drained => return,
                _ = &mut notified => {}
                _ = tokio::time::sleep(Duration::from_millis(50)) => {}
            }

            if stream_ctx.runtime.is_draining() || stream_ctx.store.is_closed() {
                return;
            }

            let store = stream_ctx.store.clone();
            let next_res = tokio::task::spawn_blocking(move || {
                store.read_events_after(caller, run_id, last_emitted)
            })
            .await;
            match next_res {
                Ok(Ok(next_batch)) => {
                    batch = next_batch;
                }
                Ok(Err(_)) | Err(_) => {
                    return;
                }
            }
        }
    });

    Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "text/event-stream")
        .header("cache-control", "no-cache")
        .body(Body::new(SseBody { rx }))
        .unwrap()
}

struct SseBody {
    rx: tokio::sync::mpsc::Receiver<Bytes>,
}

impl hyper::body::Body for SseBody {
    type Data = Bytes;
    type Error = std::convert::Infallible;

    fn poll_frame(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Result<hyper::body::Frame<Self::Data>, Self::Error>>> {
        match self.rx.poll_recv(cx) {
            std::task::Poll::Ready(Some(bytes)) => {
                std::task::Poll::Ready(Some(Ok(hyper::body::Frame::data(bytes))))
            }
            std::task::Poll::Ready(None) => std::task::Poll::Ready(None),
            std::task::Poll::Pending => std::task::Poll::Pending,
        }
    }
}

fn format_sse_event(event: &Event) -> String {
    let data = serde_json::to_string(event).unwrap_or_else(|_| "{}".to_string());
    format!(
        "id: {}\nevent: {}\ndata: {}\n\n",
        event.seq, event.event_type, data
    )
}

fn parse_run_id_param(raw: &str) -> Result<Uuid, Response> {
    Uuid::parse_str(raw).map_err(|_| {
        error_response(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "invalid run_id path parameter",
            json!({}),
            false,
        )
    })
}

fn parse_after_query(query: Option<&str>) -> Result<i64, Response> {
    let Some(query) = query else {
        return Ok(0);
    };
    if query.is_empty() {
        return Ok(0);
    }
    let mut after: Option<i64> = None;
    for pair in query.split('&') {
        let Some((key, val)) = pair.split_once('=') else {
            return Err(error_response(
                StatusCode::BAD_REQUEST,
                "invalid_cursor",
                "malformed watch query parameter",
                json!({}),
                false,
            ));
        };
        if key != "after" {
            return Err(error_response(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                "unknown watch query parameter",
                json!({}),
                false,
            ));
        }
        if after.is_some() {
            return Err(error_response(
                StatusCode::BAD_REQUEST,
                "invalid_cursor",
                "duplicate after query parameter",
                json!({}),
                false,
            ));
        }
        if val.is_empty() || !val.bytes().all(|b| b.is_ascii_digit()) {
            return Err(error_response(
                StatusCode::BAD_REQUEST,
                "invalid_cursor",
                "after cursor must be a non-negative integer",
                json!({}),
                false,
            ));
        }
        let parsed = val.parse::<i64>().map_err(|_| {
            error_response(
                StatusCode::BAD_REQUEST,
                "invalid_cursor",
                "after cursor out of range",
                json!({}),
                false,
            )
        })?;
        if !(0..=MAX_CURSOR).contains(&parsed) {
            return Err(error_response(
                StatusCode::BAD_REQUEST,
                "invalid_cursor",
                "after cursor out of range",
                json!({}),
                false,
            ));
        }
        after = Some(parsed);
    }
    Ok(after.unwrap_or(0))
}

fn execution_error_response(err: &apollo_core::execution::ExecutionError) -> Response {
    let status = StatusCode::from_u16(err.http_status()).unwrap_or(StatusCode::CONFLICT);
    error_response(status, err.code(), &err.to_string(), json!({}), false)
}

/// v1.1 `already_terminal` for Stop and Retry: the same snapshot and receipt projection as
/// `GET /v1/runs/{run_id}`, read in one transaction under current history access.
async fn already_terminal_with_receipt(ctx: &ApiContext, run_id: Uuid) -> Response {
    let caller = CallerContext {
        profile_id: ctx.runtime.profile_id,
        can_read_history: true,
    };
    let store = ctx.store.clone();
    match tokio::task::spawn_blocking(move || store.get_run_snapshot_with_execution(caller, run_id))
        .await
    {
        Ok(Ok((snapshot, execution))) => already_terminal_v11_response(snapshot, execution),
        Ok(Err(err)) => run_error_response(err),
        Err(err) => error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            &format!("already_terminal snapshot task join error: {err}"),
            json!({}),
            false,
        ),
    }
}

fn already_terminal_v11_response(
    snapshot: apollo_core::wire::Snapshot,
    execution: Option<ExecutionReceipt>,
) -> Response {
    let details = serde_json::to_value(SnapshotV11 {
        snapshot,
        execution,
    })
    .unwrap_or_else(|_| json!({}));
    error_response(
        StatusCode::CONFLICT,
        "already_terminal",
        "run is already terminal",
        details,
        false,
    )
}

fn run_error_response(err: RunError) -> Response {
    match err {
        RunError::Execution(err) => execution_error_response(&err),
        RunError::InvalidRequest(msg) => error_response(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            &msg,
            json!({}),
            false,
        ),
        RunError::InvalidCursor(msg) => error_response(
            StatusCode::BAD_REQUEST,
            "invalid_cursor",
            &msg,
            json!({}),
            false,
        ),
        RunError::CursorExpired {
            current_cursor_seq,
            min_retained_seq,
        } => error_response(
            StatusCode::GONE,
            "cursor_expired",
            "cursor expired",
            json!({
                "current_cursor_seq": current_cursor_seq,
                "min_retained_seq": min_retained_seq,
            }),
            false,
        ),
        RunError::GrantRevoked(msg) => error_response(
            StatusCode::FORBIDDEN,
            "grant_revoked",
            &msg,
            json!({}),
            false,
        ),
        RunError::NotFound(msg) => {
            error_response(StatusCode::NOT_FOUND, "not_found", &msg, json!({}), false)
        }
        RunError::IdempotencyConflict => error_response(
            StatusCode::CONFLICT,
            "idempotency_conflict",
            "idempotency conflict",
            json!({}),
            false,
        ),
        RunError::StaleAttempt(msg) => error_response(
            StatusCode::CONFLICT,
            "stale_attempt",
            &msg,
            json!({}),
            false,
        ),
        RunError::RunAlreadyActive(msg) => error_response(
            StatusCode::CONFLICT,
            "run_already_active",
            &msg,
            json!({}),
            false,
        ),
        RunError::AlreadyTerminal(snapshot) => {
            let details = serde_json::to_value(snapshot.as_ref()).unwrap_or_else(|_| json!({}));
            error_response(
                StatusCode::CONFLICT,
                "already_terminal",
                "run is already terminal",
                details,
                false,
            )
        }
        RunError::ReconciliationRequired(msg) => error_response(
            StatusCode::CONFLICT,
            "reconciliation_required",
            &msg,
            json!({}),
            false,
        ),
        RunError::DecisionConflict(msg) => error_response(
            StatusCode::CONFLICT,
            "decision_conflict",
            &msg,
            json!({}),
            false,
        ),
        RunError::DecisionClosed(msg) => error_response(
            StatusCode::CONFLICT,
            "decision_closed",
            &msg,
            json!({}),
            false,
        ),
        RunError::EvidenceUnavailable(msg) => error_response(
            StatusCode::GONE,
            "evidence_unavailable",
            &msg,
            json!({}),
            false,
        ),
        RunError::ServiceDraining => error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "service_draining",
            "service draining",
            json!({}),
            false,
        ),
        RunError::Internal(msg) => error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            &msg,
            json!({}),
            false,
        ),
    }
}

fn extract_idempotency_key(headers: &HeaderMap) -> Result<IdempotencyKey, Response> {
    let values: Vec<_> = headers.get_all("idempotency-key").iter().collect();
    if values.len() != 1 {
        return Err(error_response(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "missing or duplicate Idempotency-Key header",
            json!({}),
            false,
        ));
    }
    let raw = values[0].to_str().map_err(|_| {
        error_response(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "invalid Idempotency-Key header",
            json!({}),
            false,
        )
    })?;
    IdempotencyKey::parse(raw).map_err(admission_error_response)
}

fn admission_error_response(err: AdmissionError) -> Response {
    let status = match &err {
        AdmissionError::InvalidRequest(_) => StatusCode::BAD_REQUEST,
        AdmissionError::GrantRevoked(_) => StatusCode::FORBIDDEN,
        AdmissionError::NotFound(_) => StatusCode::NOT_FOUND,
        AdmissionError::IdempotencyConflict => StatusCode::CONFLICT,
        AdmissionError::ServiceDraining => StatusCode::SERVICE_UNAVAILABLE,
        AdmissionError::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
        AdmissionError::Execution(inner) => {
            StatusCode::from_u16(inner.http_status()).unwrap_or(StatusCode::CONFLICT)
        }
    };
    error_response(status, err.code(), &err.to_string(), json!({}), false)
}

fn auth_and_version(
    ctx: &ApiContext,
    headers: &HeaderMap,
    require_version: bool,
) -> Result<Version, Response> {
    if deny_browser_headers(headers) {
        return Err(error_response(
            StatusCode::FORBIDDEN,
            "origin_not_allowed",
            "origin not allowed",
            json!({}),
            false,
        ));
    }
    let expected_host = format!("127.0.0.1:{}", ctx.runtime.port());
    let hosts: Vec<_> = headers.get_all("host").iter().collect();
    if hosts.len() != 1 {
        return Err(error_response(
            StatusCode::FORBIDDEN,
            "invalid_host",
            "invalid host",
            json!({}),
            false,
        ));
    }
    if hosts[0].to_str().ok() != Some(expected_host.as_str()) {
        return Err(error_response(
            StatusCode::FORBIDDEN,
            "invalid_host",
            "invalid host",
            json!({}),
            false,
        ));
    }

    let auth = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let bearer = auth.strip_prefix("Bearer ").unwrap_or("");
    let token_ok = constant_time_eq(bearer.as_bytes(), ctx.runtime.bearer_token.as_bytes());
    if !token_ok {
        return Err(error_response(
            StatusCode::UNAUTHORIZED,
            "invalid_credential",
            "invalid credential",
            json!({}),
            true,
        ));
    }
    let instance = headers
        .get("x-apollo-instance-id")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let instance_ok = constant_time_eq(
        instance.as_bytes(),
        ctx.runtime.instance_id.to_string().as_bytes(),
    );
    if !instance_ok {
        return Err(error_response(
            StatusCode::UNAUTHORIZED,
            "instance_mismatch",
            "instance mismatch",
            json!({}),
            true,
        ));
    }

    let version_header = headers
        .get("x-apollo-protocol-version")
        .and_then(|v| v.to_str().ok());
    let client_version = match version_header {
        Some(raw) => parse_version(raw).ok_or_else(|| {
            error_response(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                "invalid protocol version",
                json!({}),
                false,
            )
        })?,
        None if require_version => {
            return Err(error_response(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                "missing protocol version",
                json!({}),
                false,
            ))
        }
        None => apollo_core::protocol::PROTOCOL_VERSION,
    };
    match negotiate(client_version, PROTOCOL_RANGE) {
        Ok(v) => Ok(v),
        Err(NegotiationError::MajorIncompatible) => Err(error_response(
            StatusCode::BAD_REQUEST,
            "protocol_major_incompatible",
            "protocol major incompatible",
            json!({"protocol_range": PROTOCOL_RANGE}),
            false,
        )),
        Err(NegotiationError::MinorUnsupported) => Err(error_response(
            StatusCode::BAD_REQUEST,
            "protocol_minor_unsupported",
            "protocol minor unsupported",
            json!({"protocol_range": PROTOCOL_RANGE}),
            false,
        )),
    }
}

fn deny_browser_headers(headers: &HeaderMap) -> bool {
    const DENY: &[&str] = &[
        "origin",
        "access-control-request-method",
        "access-control-request-headers",
    ];
    if DENY.iter().any(|name| headers.contains_key(*name)) {
        return true;
    }
    headers
        .iter()
        .any(|(name, _)| name.as_str().to_ascii_lowercase().starts_with("sec-fetch-"))
}

fn parse_version(raw: &str) -> Option<Version> {
    let (major, minor) = raw.split_once('.')?;
    Some(Version {
        major: major.parse().ok()?,
        minor: minor.parse().ok()?,
    })
}

async fn register_project(
    State(ctx): State<Arc<ApiContext>>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if let Err(resp) = auth_and_version(&ctx, &headers, true) {
        return resp;
    }
    if ctx.runtime.is_draining() || ctx.store.is_closed() {
        return error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "service_draining",
            "service draining",
            json!({}),
            false,
        );
    }
    let idempotency_key = match extract_idempotency_key(&headers) {
        Ok(key) => key,
        Err(resp) => return resp,
    };
    let body_bytes = match to_bytes(body, MAX_REQUEST_BYTES).await {
        Ok(bytes) => bytes,
        Err(_) => {
            return error_response(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                "request body exceeds max_request_bytes",
                json!({}),
                false,
            );
        }
    };
    let req = match parse_strict_register_project_json(&body_bytes) {
        Ok(req) => req,
        Err(err) => return provisioning_error_response(err),
    };
    let payload = match SemanticRegisterProjectPayload::from_request(&req) {
        Ok(payload) => payload,
        Err(err) => return provisioning_error_response(err),
    };
    let caller = CallerContext {
        profile_id: ctx.runtime.profile_id,
        can_read_history: true,
    };
    let store = ctx.store.clone();
    match tokio::task::spawn_blocking(move || {
        store.register_project(caller, &idempotency_key, &payload)
    })
    .await
    {
        Ok(Ok(data)) => {
            (StatusCode::OK, Json(ProjectRegistrationEnvelope { data })).into_response()
        }
        Ok(Err(err)) => provisioning_error_response(err),
        Err(err) => error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            &format!("register_project join error: {err}"),
            json!({}),
            false,
        ),
    }
}

async fn list_projects(State(ctx): State<Arc<ApiContext>>, headers: HeaderMap) -> Response {
    if let Err(resp) = auth_and_version(&ctx, &headers, true) {
        return resp;
    }
    let caller = CallerContext {
        profile_id: ctx.runtime.profile_id,
        can_read_history: true,
    };
    let store = ctx.store.clone();
    match tokio::task::spawn_blocking(move || store.list_projects(caller)).await {
        Ok(Ok(data)) => (StatusCode::OK, Json(ProjectListEnvelope { data })).into_response(),
        Ok(Err(err)) => provisioning_error_response(err),
        Err(err) => error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            &format!("list_projects join error: {err}"),
            json!({}),
            false,
        ),
    }
}

async fn get_project(
    State(ctx): State<Arc<ApiContext>>,
    headers: HeaderMap,
    AxumPath(project_id): AxumPath<String>,
) -> Response {
    if let Err(resp) = auth_and_version(&ctx, &headers, true) {
        return resp;
    }
    if let Err(err) = validate_opaque_id("project_id", &project_id) {
        return provisioning_error_response(err);
    }
    let caller = CallerContext {
        profile_id: ctx.runtime.profile_id,
        can_read_history: true,
    };
    let store = ctx.store.clone();
    match tokio::task::spawn_blocking(move || store.get_project(caller, &project_id)).await {
        Ok(Ok(data)) => (StatusCode::OK, Json(ProjectRecordEnvelope { data })).into_response(),
        Ok(Err(err)) => provisioning_error_response(err),
        Err(err) => error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            &format!("get_project join error: {err}"),
            json!({}),
            false,
        ),
    }
}

async fn revoke_project(
    State(ctx): State<Arc<ApiContext>>,
    headers: HeaderMap,
    AxumPath(project_id): AxumPath<String>,
    body: Body,
) -> Response {
    if let Err(resp) = auth_and_version(&ctx, &headers, true) {
        return resp;
    }
    if ctx.runtime.is_draining() || ctx.store.is_closed() {
        return error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "service_draining",
            "service draining",
            json!({}),
            false,
        );
    }
    if let Err(err) = validate_opaque_id("project_id", &project_id) {
        return provisioning_error_response(err);
    }
    match to_bytes(body, 64).await {
        Ok(bytes) if bytes.is_empty() => {}
        _ => {
            return error_response(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                "revoke takes no request body",
                json!({}),
                false,
            );
        }
    }
    let caller = CallerContext {
        profile_id: ctx.runtime.profile_id,
        can_read_history: true,
    };
    let store = ctx.store.clone();
    match tokio::task::spawn_blocking(move || store.revoke_project(caller, &project_id)).await {
        Ok(Ok(data)) => (StatusCode::OK, Json(GrantRevocationEnvelope { data })).into_response(),
        Ok(Err(err)) => provisioning_error_response(err),
        Err(err) => error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            &format!("revoke_project join error: {err}"),
            json!({}),
            false,
        ),
    }
}

async fn register_source(
    State(ctx): State<Arc<ApiContext>>,
    headers: HeaderMap,
    AxumPath(project_id): AxumPath<String>,
    body: Body,
) -> Response {
    if let Err(resp) = auth_and_version(&ctx, &headers, true) {
        return resp;
    }
    if ctx.runtime.is_draining() || ctx.store.is_closed() {
        return error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "service_draining",
            "service draining",
            json!({}),
            false,
        );
    }
    if let Err(err) = validate_opaque_id("project_id", &project_id) {
        return provisioning_error_response(err);
    }
    let idempotency_key = match extract_idempotency_key(&headers) {
        Ok(key) => key,
        Err(resp) => return resp,
    };
    let body_bytes = match to_bytes(body, MAX_REQUEST_BYTES).await {
        Ok(bytes) => bytes,
        Err(_) => {
            return error_response(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                "request body exceeds max_request_bytes",
                json!({}),
                false,
            );
        }
    };
    let req = match parse_strict_register_source_json(&body_bytes) {
        Ok(req) => req,
        Err(err) => return provisioning_error_response(err),
    };
    let payload = match SemanticRegisterSourcePayload::from_request(&project_id, &req) {
        Ok(payload) => payload,
        Err(err) => return provisioning_error_response(err),
    };
    let caller = CallerContext {
        profile_id: ctx.runtime.profile_id,
        can_read_history: true,
    };
    let store = ctx.store.clone();
    match tokio::task::spawn_blocking(move || {
        store.register_source(caller, &idempotency_key, &payload)
    })
    .await
    {
        Ok(Ok(data)) => (StatusCode::OK, Json(SourceRegistrationEnvelope { data })).into_response(),
        Ok(Err(err)) => provisioning_error_response(err),
        Err(err) => error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            &format!("register_source join error: {err}"),
            json!({}),
            false,
        ),
    }
}

async fn list_sources(
    State(ctx): State<Arc<ApiContext>>,
    headers: HeaderMap,
    AxumPath(project_id): AxumPath<String>,
) -> Response {
    if let Err(resp) = auth_and_version(&ctx, &headers, true) {
        return resp;
    }
    if let Err(err) = validate_opaque_id("project_id", &project_id) {
        return provisioning_error_response(err);
    }
    let caller = CallerContext {
        profile_id: ctx.runtime.profile_id,
        can_read_history: true,
    };
    let store = ctx.store.clone();
    match tokio::task::spawn_blocking(move || store.list_sources(caller, &project_id)).await {
        Ok(Ok(data)) => (StatusCode::OK, Json(SourceListEnvelope { data })).into_response(),
        Ok(Err(err)) => provisioning_error_response(err),
        Err(err) => error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            &format!("list_sources join error: {err}"),
            json!({}),
            false,
        ),
    }
}

async fn get_source(
    State(ctx): State<Arc<ApiContext>>,
    headers: HeaderMap,
    AxumPath((project_id, source_id)): AxumPath<(String, String)>,
) -> Response {
    if let Err(resp) = auth_and_version(&ctx, &headers, true) {
        return resp;
    }
    if let Err(err) = validate_opaque_id("project_id", &project_id) {
        return provisioning_error_response(err);
    }
    if let Err(err) = validate_opaque_id("source_id", &source_id) {
        return provisioning_error_response(err);
    }
    let caller = CallerContext {
        profile_id: ctx.runtime.profile_id,
        can_read_history: true,
    };
    let store = ctx.store.clone();
    match tokio::task::spawn_blocking(move || store.get_source(caller, &project_id, &source_id))
        .await
    {
        Ok(Ok(data)) => (StatusCode::OK, Json(SourceRecordEnvelope { data })).into_response(),
        Ok(Err(err)) => provisioning_error_response(err),
        Err(err) => error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            &format!("get_source join error: {err}"),
            json!({}),
            false,
        ),
    }
}

async fn revoke_source(
    State(ctx): State<Arc<ApiContext>>,
    headers: HeaderMap,
    AxumPath((project_id, source_id)): AxumPath<(String, String)>,
    body: Body,
) -> Response {
    if let Err(resp) = auth_and_version(&ctx, &headers, true) {
        return resp;
    }
    if ctx.runtime.is_draining() || ctx.store.is_closed() {
        return error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "service_draining",
            "service draining",
            json!({}),
            false,
        );
    }
    if let Err(err) = validate_opaque_id("project_id", &project_id) {
        return provisioning_error_response(err);
    }
    if let Err(err) = validate_opaque_id("source_id", &source_id) {
        return provisioning_error_response(err);
    }
    match to_bytes(body, 64).await {
        Ok(bytes) if bytes.is_empty() => {}
        _ => {
            return error_response(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                "revoke takes no request body",
                json!({}),
                false,
            );
        }
    }
    let caller = CallerContext {
        profile_id: ctx.runtime.profile_id,
        can_read_history: true,
    };
    let store = ctx.store.clone();
    match tokio::task::spawn_blocking(move || store.revoke_source(caller, &project_id, &source_id))
        .await
    {
        Ok(Ok(data)) => (StatusCode::OK, Json(GrantRevocationEnvelope { data })).into_response(),
        Ok(Err(err)) => provisioning_error_response(err),
        Err(err) => error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            &format!("revoke_source join error: {err}"),
            json!({}),
            false,
        ),
    }
}

fn provisioning_error_response(err: ProvisioningError) -> Response {
    let status = match &err {
        ProvisioningError::InvalidRequest(_) | ProvisioningError::OverlapsWorkspace => {
            StatusCode::BAD_REQUEST
        }
        ProvisioningError::GrantRevoked(_) | ProvisioningError::ScopeEscape(_) => {
            StatusCode::FORBIDDEN
        }
        ProvisioningError::NotFound(_) => StatusCode::NOT_FOUND,
        ProvisioningError::IdempotencyConflict | ProvisioningError::AlreadyExists(_) => {
            StatusCode::CONFLICT
        }
        ProvisioningError::ServiceDraining => StatusCode::SERVICE_UNAVAILABLE,
        ProvisioningError::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
    };
    let details = if matches!(err, ProvisioningError::OverlapsWorkspace) {
        json!({ "reason": "overlaps_workspace" })
    } else {
        json!({})
    };
    error_response(status, err.code(), &err.to_string(), details, false)
}

fn error_response(
    status: StatusCode,
    code: &str,
    message: &str,
    details: serde_json::Value,
    challenge: bool,
) -> Response {
    let body = ErrorEnvelopeOuter {
        error: ErrorBody {
            code: code.into(),
            message: message.into(),
            details,
        },
    };
    let mut builder = Response::builder().status(status);
    if challenge {
        builder = builder.header("www-authenticate", "Bearer");
    }
    builder
        .header("content-type", "application/json")
        .body(axum::body::Body::from(
            serde_json::to_string(&body).unwrap(),
        ))
        .unwrap()
}
