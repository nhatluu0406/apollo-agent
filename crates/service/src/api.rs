use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

use apollo_core::admission::{
    parse_strict_submit_json, AdmissionError, CallerContext, IdempotencyKey, SemanticSubmitPayload,
    MAX_REQUEST_BYTES,
};
use apollo_core::protocol::{negotiate, NegotiationError, Version, PROTOCOL_RANGE};
use apollo_core::wire::{
    AdmissionEnvelope, Capabilities, CapabilitiesEnvelope, ErrorBody, ErrorEnvelopeOuter, Limits,
    ServiceState, Status, StatusEnvelope,
};
use apollo_core::SERVICE_VERSION;
use axum::body::{to_bytes, Body};
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use constant_time_eq::constant_time_eq;
use serde_json::json;
use tokio::sync::Notify;

use crate::runtime::RuntimeState;
use crate::store::StateStore;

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

    fn take_if_kind(&self, expected: MutationFaultKind) -> bool {
        self.kind == expected && self.armed.swap(false, Ordering::SeqCst)
    }
}

#[derive(Default, Clone)]
pub struct FixtureHooks {
    pub status_request_counter: Option<Arc<AtomicUsize>>,
    pub post_tasks_counter: Option<Arc<AtomicUsize>>,
    pub mutation_fault: Option<Arc<MutationFaultControl>>,
}

#[derive(Clone)]
pub struct ApiContext {
    pub runtime: RuntimeState,
    pub store: StateStore,
    pub fixture_hooks: FixtureHooks,
}

pub fn router(ctx: ApiContext) -> Router {
    Router::new()
        .route("/v1/status", get(status))
        .route("/v1/capabilities", get(capabilities))
        .route(
            "/v1/tasks",
            post(submit_task).layer(DefaultBodyLimit::disable()),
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
                protocol_range: ctx.runtime.protocol_range,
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

async fn submit_task(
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

    let submit = match parse_strict_submit_json(&body_bytes) {
        Ok(submit) => submit,
        Err(err) => return admission_error_response(err),
    };
    let semantic_payload = match SemanticSubmitPayload::from_submit(&submit) {
        Ok(payload) => payload,
        Err(err) => return admission_error_response(err),
    };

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

    if let Some(fault) = ctx.fixture_hooks.mutation_fault.as_ref() {
        if fault.take_if_kind(MutationFaultKind::DropAfterCommit) {
            fault.abort_conn.notify_waiters();
            return std::future::pending::<Response>().await;
        }
    }

    (StatusCode::OK, Json(AdmissionEnvelope { data: admission })).into_response()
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
