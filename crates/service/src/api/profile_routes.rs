//! R1.0a profile backup routes (`contracts/v1/profile-backup.md` section 3). Handlers stay thin:
//! authenticate, parse the strict body and call [`crate::backup::ProfileBackups`].

use std::sync::Arc;

use apollo_core::admission::MAX_REQUEST_BYTES;
use apollo_core::backup::{CreateProfileBackup, ProfileBackupPlanRequest};
use axum::body::{to_bytes, Body};
use axum::extract::{DefaultBodyLimit, Path as AxumPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::json;
use uuid::Uuid;

use super::{auth_and_version, error_response, extract_idempotency_key, ApiContext};
use crate::backup::{BackupError, ProfileBackups};
use crate::workspace::WsError;

pub(super) fn routes(router: Router<Arc<ApiContext>>) -> Router<Arc<ApiContext>> {
    router
        .route(
            "/v1/profile/backup-plans",
            post(plan).layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/v1/profile/backups",
            post(create).layer(DefaultBodyLimit::disable()),
        )
        .route("/v1/profile/backups/{operation_id}", get(operation))
}

fn backup_error(err: BackupError) -> Response {
    let status = StatusCode::from_u16(err.http_status()).unwrap_or(StatusCode::CONFLICT);
    error_response(status, err.code(), &err.message(), err.details(), false)
}

fn bad(message: &str) -> Response {
    error_response(
        StatusCode::BAD_REQUEST,
        "invalid_request",
        message,
        json!({}),
        false,
    )
}

fn gate(ctx: &ApiContext, headers: &HeaderMap, mutation: bool) -> Result<(), Response> {
    auth_and_version(ctx, headers, true).map(|_| ())?;
    if mutation && (ctx.runtime.is_draining() || ctx.store.is_closed()) {
        return Err(backup_error(BackupError::Workspace(
            WsError::ServiceDraining,
        )));
    }
    Ok(())
}

async fn run<T, F>(ctx: Arc<ApiContext>, f: F) -> Response
where
    T: Serialize + Send + 'static,
    F: FnOnce(Arc<ProfileBackups>) -> Result<T, BackupError> + Send + 'static,
{
    let backups = Arc::clone(&ctx.backups);
    match tokio::task::spawn_blocking(move || f(backups)).await {
        Ok(Ok(data)) => (StatusCode::OK, Json(json!({ "data": data }))).into_response(),
        Ok(Err(err)) => backup_error(err),
        Err(err) => backup_error(BackupError::Internal(format!("join error: {err}"))),
    }
}

async fn body_json<T: DeserializeOwned>(body: Body) -> Result<T, Response> {
    let bytes = to_bytes(body, MAX_REQUEST_BYTES)
        .await
        .map_err(|_| bad("request body exceeds the limit of this route"))?;
    apollo_core::admission::parse_strict_request_within(&bytes, MAX_REQUEST_BYTES, "request")
        .map_err(|e| bad(&e))
}

macro_rules! try_resp {
    ($e:expr) => {
        match $e {
            Ok(v) => v,
            Err(resp) => return resp,
        }
    };
}

async fn plan(State(ctx): State<Arc<ApiContext>>, headers: HeaderMap, body: Body) -> Response {
    try_resp!(gate(&ctx, &headers, true));
    let req: ProfileBackupPlanRequest = try_resp!(body_json(body).await);
    run(ctx, move |b| b.plan(&req)).await
}

async fn create(State(ctx): State<Arc<ApiContext>>, headers: HeaderMap, body: Body) -> Response {
    try_resp!(gate(&ctx, &headers, true));
    let key = try_resp!(extract_idempotency_key(&headers))
        .as_str()
        .to_string();
    let req: CreateProfileBackup = try_resp!(body_json(body).await);
    run(ctx, move |b| b.create(&key, &req)).await
}

async fn operation(
    State(ctx): State<Arc<ApiContext>>,
    headers: HeaderMap,
    AxumPath(raw): AxumPath<String>,
) -> Response {
    try_resp!(gate(&ctx, &headers, false));
    let Ok(id) = Uuid::parse_str(&raw) else {
        return bad("invalid identifier");
    };
    run(ctx, move |b| b.operation(id)).await
}
