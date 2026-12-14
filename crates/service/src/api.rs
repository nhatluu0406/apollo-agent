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
    match auth_and_version(&ctx, &headers) {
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
    match auth_and_version(&ctx, &headers) {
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

fn auth_and_version(ctx: &ApiContext, headers: &HeaderMap) -> Result<Version, Response> {
    if deny_browser_headers(headers) {
        return Err(error_response(
            StatusCode::FORBIDDEN,
            "origin_not_allowed",
            "origin not allowed",
            json!({}),
        ));
    }
    let expected_host = format!("127.0.0.1:{}", ctx.runtime.port());
    match headers.get("host").and_then(|v| v.to_str().ok()) {
        Some(host) if host == expected_host => {}
        _ => {
            return Err(error_response(
                StatusCode::FORBIDDEN,
                "invalid_host",
                "invalid host",
                json!({}),
            ))
        }
    }

    if ctx.runtime.is_draining() {
        return Err(error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "service_draining",
            "service draining",
            json!({}),
        ));
    }

    let auth = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let bearer = auth.strip_prefix("Bearer ").unwrap_or("");
    let token_ok = constant_time_eq(bearer.as_bytes(), ctx.runtime.bearer_token.as_bytes());
    let instance = headers
        .get("x-apollo-instance-id")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let instance_ok = constant_time_eq(
        instance.as_bytes(),
        ctx.runtime.instance_id.to_string().as_bytes(),
    );
    if !token_ok || !instance_ok {
        return Err(error_response(
            StatusCode::UNAUTHORIZED,
            if !instance_ok {
                "instance_mismatch"
            } else {
                "invalid_credential"
            },
            "invalid credential",
            json!({}),
        ));
    }

    let version_header = headers
        .get("x-apollo-protocol-version")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("1.0");
    let client_version = parse_version(version_header).ok_or_else(|| {
        error_response(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "invalid protocol version",
            json!({}),
        )
    })?;
    match negotiate(client_version, PROTOCOL_RANGE) {
        Ok(v) => Ok(v),
        Err(NegotiationError::MajorIncompatible) => Err(error_response(
            StatusCode::BAD_REQUEST,
            "protocol_major_incompatible",
            "protocol major incompatible",
            json!({"protocol_range": PROTOCOL_RANGE}),
        )),
        Err(NegotiationError::MinorUnsupported) => Err(error_response(
            StatusCode::BAD_REQUEST,
            "protocol_minor_unsupported",
            "protocol minor unsupported",
            json!({"protocol_range": PROTOCOL_RANGE}),
        )),
    }
}

fn deny_browser_headers(headers: &HeaderMap) -> bool {
    const DENY: &[&str] = &[
        "origin",
        "access-control-request-method",
        "access-control-request-headers",
        "sec-fetch-site",
        "sec-fetch-mode",
        "sec-fetch-dest",
    ];
    DENY.iter().any(|name| headers.contains_key(*name))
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
) -> Response {
    let body = ErrorEnvelopeOuter {
        error: ErrorBody {
            code: code.into(),
            message: message.into(),
            details,
        },
    };
    (status, Json(body)).into_response()
}
