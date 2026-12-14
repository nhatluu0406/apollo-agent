use std::sync::Arc;

use apollo_core::protocol::{negotiate, NegotiationError, Version, PROTOCOL_RANGE};
use apollo_core::wire::{
    Capabilities, CapabilitiesEnvelope, ErrorBody, ErrorEnvelopeOuter, Limits, ServiceState,
    Status, StatusEnvelope,
};
use apollo_core::SERVICE_VERSION;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use constant_time_eq::constant_time_eq;
use serde_json::json;

use crate::runtime::RuntimeState;

#[derive(Clone)]
pub struct ApiContext {
    pub runtime: RuntimeState,
}

pub fn router(ctx: ApiContext) -> Router {
    Router::new()
        .route("/v1/status", get(status))
        .route("/v1/capabilities", get(capabilities))
        .with_state(Arc::new(ctx))
}

async fn status(State(ctx): State<Arc<ApiContext>>, headers: HeaderMap) -> impl IntoResponse {
    match auth_and_version(&ctx, &headers, true) {
        Ok(_version) => {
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
            let data = Capabilities {
                protocol_version: version,
                features,
                limits: Limits {
                    max_request_bytes: 16_384,
                    extra: Default::default(),
                },
                extra: Default::default(),
            };
            (StatusCode::OK, Json(CapabilitiesEnvelope { data })).into_response()
        }
        Err(resp) => resp,
    }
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
