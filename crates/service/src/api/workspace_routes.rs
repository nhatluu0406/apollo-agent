//! FD1.2a workspace and document routes (`contracts/v1/documents.md` section 8.1). Handlers stay
//! thin: authenticate, parse the strict body, and call [`crate::workspace::Workspaces`].

use std::sync::Arc;

use apollo_core::admission::MAX_REQUEST_BYTES;
use apollo_core::documents::{
    BackupPlanRequest, CreateBackup, CreateDocument, LocateWorkspace, RelocateWorkspace,
    RestoreRevision, RestoreWorkspace, SelectWorkspace, WorkspaceCheck, WriteRevision,
};
use axum::body::{to_bytes, Body};
use axum::extract::{DefaultBodyLimit, Path as AxumPath, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::json;
use uuid::Uuid;

use super::{
    auth_and_version, error_response, extract_idempotency_key, first_query_value, ApiContext,
};
use crate::workspace::{Workspaces, WsError};

pub(super) fn routes(router: Router<Arc<ApiContext>>) -> Router<Arc<ApiContext>> {
    router
        .route("/v1/workspace", get(get_status))
        .route(
            "/v1/workspace/check",
            post(check).layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/v1/workspace/select",
            post(select).layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/v1/workspace/locate",
            post(locate).layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/v1/workspace/relocate",
            post(relocate).layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/v1/workspace/backup-plans",
            post(backup_plan).layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/v1/workspace/backups",
            post(backup).layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/v1/workspace/restore",
            post(restore).layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/v1/workspace/operations/{operation_id}",
            get(get_operation),
        )
        .route(
            "/v1/workspace/operations/{operation_id}/cancel",
            post(cancel).layer(DefaultBodyLimit::disable()),
        )
        .route("/v1/collections", get(list_collections))
        .route(
            "/v1/collections/{collection_id}/documents",
            get(list_documents)
                .post(create_document)
                .layer(DefaultBodyLimit::disable()),
        )
        .route("/v1/documents/{document_id}", get(get_document))
        .route(
            "/v1/documents/{document_id}/revisions",
            get(history)
                .post(write_revision)
                .layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/v1/documents/{document_id}/revisions/{revision}",
            get(get_revision),
        )
        .route(
            "/v1/documents/{document_id}/revisions/{revision}/content",
            get(content),
        )
        .route(
            "/v1/documents/{document_id}/restore",
            post(restore_revision).layer(DefaultBodyLimit::disable()),
        )
        .route("/v1/documents/{document_id}/edges", get(edges))
}

fn ws_error(err: WsError) -> Response {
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

/// Authentication, protocol and drain checks. Every handler runs this before it reads a header,
/// a path parameter or the body, as the other API routes do.
fn gate(ctx: &ApiContext, headers: &HeaderMap, mutation: bool) -> Result<(), Response> {
    auth_and_version(ctx, headers, true).map(|_| ())?;
    if mutation && (ctx.runtime.is_draining() || ctx.store.is_closed()) {
        return Err(ws_error(WsError::ServiceDraining));
    }
    Ok(())
}

/// Runs `f` on a blocking thread after [`gate`] and wraps the result as `{"data": ...}`.
async fn run<T, F>(ctx: Arc<ApiContext>, f: F) -> Response
where
    T: Serialize + Send + 'static,
    F: FnOnce(Arc<Workspaces>) -> Result<T, WsError> + Send + 'static,
{
    let ws = Arc::clone(&ctx.workspaces);
    match tokio::task::spawn_blocking(move || f(ws)).await {
        Ok(Ok(data)) => (StatusCode::OK, Json(json!({ "data": data }))).into_response(),
        Ok(Err(err)) => ws_error(err),
        Err(err) => ws_error(WsError::Internal(format!("join error: {err}"))),
    }
}

async fn body_json<T: DeserializeOwned>(body: Body) -> Result<T, Response> {
    body_json_within(body, MAX_REQUEST_BYTES).await
}

/// A document create or write carries up to 16 MiB of Markdown as base64 in JSON.
const MAX_DOCUMENT_REQUEST_BYTES: usize = 24 * 1024 * 1024;

async fn document_json<T: DeserializeOwned>(body: Body) -> Result<T, Response> {
    body_json_within(body, MAX_DOCUMENT_REQUEST_BYTES).await
}

async fn body_json_within<T: DeserializeOwned>(body: Body, limit: usize) -> Result<T, Response> {
    let bytes = to_bytes(body, limit)
        .await
        .map_err(|_| bad("request body exceeds the limit of this route"))?;
    apollo_core::admission::parse_strict_request_within(&bytes, limit, "request")
        .map_err(|e| bad(&e))
}

async fn empty_body(body: Body) -> Result<(), Response> {
    match to_bytes(body, 64).await {
        Ok(b) if b.is_empty() => Ok(()),
        _ => Err(bad("this request takes no body")),
    }
}

fn key(headers: &HeaderMap) -> Result<String, Response> {
    extract_idempotency_key(headers).map(|k| k.as_str().to_string())
}

fn uuid_param(raw: &str) -> Result<Uuid, Response> {
    Uuid::parse_str(raw).map_err(|_| bad("invalid identifier"))
}

macro_rules! try_resp {
    ($e:expr) => {
        match $e {
            Ok(v) => v,
            Err(resp) => return resp,
        }
    };
}

async fn get_status(State(ctx): State<Arc<ApiContext>>, headers: HeaderMap) -> Response {
    try_resp!(gate(&ctx, &headers, false));
    run(ctx, |ws| ws.status()).await
}

async fn check(State(ctx): State<Arc<ApiContext>>, headers: HeaderMap, body: Body) -> Response {
    try_resp!(gate(&ctx, &headers, true));
    let req: WorkspaceCheck = try_resp!(body_json(body).await);
    run(ctx, move |ws| ws.check(&req.target)).await
}

async fn select(State(ctx): State<Arc<ApiContext>>, headers: HeaderMap, body: Body) -> Response {
    try_resp!(gate(&ctx, &headers, true));
    let k = try_resp!(key(&headers));
    let req: SelectWorkspace = try_resp!(body_json(body).await);
    run(ctx, move |ws| ws.select(&k, &req)).await
}

async fn locate(State(ctx): State<Arc<ApiContext>>, headers: HeaderMap, body: Body) -> Response {
    try_resp!(gate(&ctx, &headers, true));
    let k = try_resp!(key(&headers));
    let req: LocateWorkspace = try_resp!(body_json(body).await);
    run(ctx, move |ws| ws.locate(&k, &req)).await
}

async fn relocate(State(ctx): State<Arc<ApiContext>>, headers: HeaderMap, body: Body) -> Response {
    try_resp!(gate(&ctx, &headers, true));
    let k = try_resp!(key(&headers));
    let req: RelocateWorkspace = try_resp!(body_json(body).await);
    run(ctx, move |ws| ws.relocate(&k, &req)).await
}

async fn backup_plan(
    State(ctx): State<Arc<ApiContext>>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    try_resp!(gate(&ctx, &headers, true));
    let req: BackupPlanRequest = try_resp!(body_json(body).await);
    run(ctx, move |ws| ws.backup_plan(&req)).await
}

async fn backup(State(ctx): State<Arc<ApiContext>>, headers: HeaderMap, body: Body) -> Response {
    try_resp!(gate(&ctx, &headers, true));
    let k = try_resp!(key(&headers));
    let req: CreateBackup = try_resp!(body_json(body).await);
    run(ctx, move |ws| ws.backup(&k, &req)).await
}

async fn restore(State(ctx): State<Arc<ApiContext>>, headers: HeaderMap, body: Body) -> Response {
    try_resp!(gate(&ctx, &headers, true));
    let k = try_resp!(key(&headers));
    let req: RestoreWorkspace = try_resp!(body_json(body).await);
    run(ctx, move |ws| ws.restore(&k, &req)).await
}

async fn get_operation(
    State(ctx): State<Arc<ApiContext>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Response {
    try_resp!(gate(&ctx, &headers, false));
    let id = try_resp!(uuid_param(&id));
    run(ctx, move |ws| ws.operation(id)).await
}

async fn cancel(
    State(ctx): State<Arc<ApiContext>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    body: Body,
) -> Response {
    try_resp!(gate(&ctx, &headers, true));
    let id = try_resp!(uuid_param(&id));
    try_resp!(empty_body(body).await);
    run(ctx, move |ws| ws.cancel(id)).await
}

async fn list_collections(State(ctx): State<Arc<ApiContext>>, headers: HeaderMap) -> Response {
    try_resp!(gate(&ctx, &headers, false));
    run(ctx, |ws| ws.list_collections()).await
}

async fn list_documents(
    State(ctx): State<Arc<ApiContext>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    uri: Uri,
) -> Response {
    try_resp!(gate(&ctx, &headers, false));
    let id = try_resp!(uuid_param(&id));
    let q = uri.query();
    let dir = first_query_value(q, "dir");
    let path = first_query_value(q, "path");
    let cursor = first_query_value(q, "cursor");
    if dir.is_some() && path.is_some() {
        return bad("dir and path are exclusive");
    }
    run(ctx, move |ws| {
        ws.list_documents(id, dir.as_deref(), path.as_deref(), cursor.as_deref())
    })
    .await
}

async fn create_document(
    State(ctx): State<Arc<ApiContext>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    body: Body,
) -> Response {
    try_resp!(gate(&ctx, &headers, true));
    let id = try_resp!(uuid_param(&id));
    let k = try_resp!(key(&headers));
    let req: CreateDocument = try_resp!(document_json(body).await);
    run(ctx, move |ws| ws.create_document(id, &k, &req)).await
}

async fn get_document(
    State(ctx): State<Arc<ApiContext>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Response {
    try_resp!(gate(&ctx, &headers, false));
    let id = try_resp!(uuid_param(&id));
    run(ctx, move |ws| ws.get_document(id)).await
}

async fn history(
    State(ctx): State<Arc<ApiContext>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    uri: Uri,
) -> Response {
    try_resp!(gate(&ctx, &headers, false));
    let id = try_resp!(uuid_param(&id));
    let cursor = first_query_value(uri.query(), "cursor");
    run(ctx, move |ws| ws.history(id, cursor.as_deref())).await
}

async fn write_revision(
    State(ctx): State<Arc<ApiContext>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    body: Body,
) -> Response {
    try_resp!(gate(&ctx, &headers, true));
    let id = try_resp!(uuid_param(&id));
    let k = try_resp!(key(&headers));
    let req: WriteRevision = try_resp!(document_json(body).await);
    run(ctx, move |ws| ws.write_revision(id, &k, &req)).await
}

fn revision_param(raw: &str) -> Result<u64, Response> {
    raw.parse::<u64>()
        .ok()
        .filter(|r| *r >= 1)
        .ok_or_else(|| bad("invalid revision"))
}

async fn get_revision(
    State(ctx): State<Arc<ApiContext>>,
    headers: HeaderMap,
    AxumPath((id, rev)): AxumPath<(String, String)>,
) -> Response {
    try_resp!(gate(&ctx, &headers, false));
    let id = try_resp!(uuid_param(&id));
    let rev = try_resp!(revision_param(&rev));
    run(ctx, move |ws| ws.get_revision(id, rev)).await
}

async fn content(
    State(ctx): State<Arc<ApiContext>>,
    headers: HeaderMap,
    AxumPath((id, rev)): AxumPath<(String, String)>,
    uri: Uri,
) -> Response {
    try_resp!(gate(&ctx, &headers, false));
    let id = try_resp!(uuid_param(&id));
    let rev = try_resp!(revision_param(&rev));
    let sha = first_query_value(uri.query(), "sha256");
    if let Some(s) = sha.as_deref() {
        if s.len() != 64
            || !s
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return bad("sha256 must be 64 lowercase hex characters");
        }
    }
    run(ctx, move |ws| ws.content(id, rev, sha.as_deref())).await
}

async fn restore_revision(
    State(ctx): State<Arc<ApiContext>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    body: Body,
) -> Response {
    try_resp!(gate(&ctx, &headers, true));
    let id = try_resp!(uuid_param(&id));
    let k = try_resp!(key(&headers));
    let req: RestoreRevision = try_resp!(body_json(body).await);
    run(ctx, move |ws| ws.restore_revision(id, &k, &req)).await
}

async fn edges(
    State(ctx): State<Arc<ApiContext>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    uri: Uri,
) -> Response {
    try_resp!(gate(&ctx, &headers, false));
    let id = try_resp!(uuid_param(&id));
    let inbound = match first_query_value(uri.query(), "direction").as_deref() {
        None | Some("out") => false,
        Some("in") => true,
        Some(_) => return bad("direction must be out or in"),
    };
    run(ctx, move |ws| ws.edges(id, inbound)).await
}
