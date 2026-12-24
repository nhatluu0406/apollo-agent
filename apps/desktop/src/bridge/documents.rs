//! Document reads (bridge contract 4.8a, documents contract 8.1). Read-only Files (WF1.2d) calls
//! them when the attached runner advertises `features.document_reads` or `features.documents`.
//! Each is one `GET` through the shared client; writes stay intents and need `documents`.

use apollo_client::connect::ApiClient;
use serde::Deserialize;
use serde_json::Value;
use tauri::ipc::Request;
use tauri::{State, WebviewWindow};
use uuid::Uuid;

use super::{accept, dispatch, offered, Bridge, BridgeError, Kind, NoArgs, Reading};

fn supported(state: &super::BridgeState) -> Result<(), BridgeError> {
    let features = &state.attached.runner.features;
    offered(features, "document_reads").or_else(|_| offered(features, "documents"))
}

/// A cursor is the runner's opaque token; it travels as one query value.
fn cursor_query(cursor: Option<&str>) -> Result<String, BridgeError> {
    match cursor {
        None => Ok(String::new()),
        Some(c)
            if !c.is_empty()
                && c.len() <= 512
                && c.bytes().all(|b| {
                    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~')
                }) =>
        {
            Ok(format!("?cursor={c}"))
        }
        Some(_) => Err(BridgeError::rejected(
            "invalid_request",
            "The page cursor is not valid.",
        )),
    }
}

async fn read(bridge: &Bridge, path: String) -> Result<Reading<Value>, BridgeError> {
    let send = |client: ApiClient, ()| async move { client.documents_get(&path).await };
    dispatch(bridge, Kind::Read, supported, send).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CollectionArgs {
    collection_id: Uuid,
    #[serde(default)]
    cursor: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct DocumentArgs {
    document_id: Uuid,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RevisionsArgs {
    document_id: Uuid,
    #[serde(default)]
    cursor: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ContentArgs {
    document_id: Uuid,
    revision: u64,
    sha256: String,
}

#[tauri::command]
pub(super) async fn collections_list(
    window: WebviewWindow,
    request: Request<'_>,
    bridge: State<'_, Bridge>,
) -> Result<Reading<Value>, BridgeError> {
    let NoArgs {} = accept(&window, &request)?;
    read(&bridge, "/v1/collections".into()).await
}

#[tauri::command]
pub(super) async fn documents_list(
    window: WebviewWindow,
    request: Request<'_>,
    bridge: State<'_, Bridge>,
) -> Result<Reading<Value>, BridgeError> {
    let CollectionArgs {
        collection_id,
        cursor,
    } = accept(&window, &request)?;
    let query = cursor_query(cursor.as_deref())?;
    read(
        &bridge,
        format!("/v1/collections/{collection_id}/documents{query}"),
    )
    .await
}

#[tauri::command]
pub(super) async fn document_get(
    window: WebviewWindow,
    request: Request<'_>,
    bridge: State<'_, Bridge>,
) -> Result<Reading<Value>, BridgeError> {
    let DocumentArgs { document_id } = accept(&window, &request)?;
    read(&bridge, format!("/v1/documents/{document_id}")).await
}

#[tauri::command]
pub(super) async fn revisions_list(
    window: WebviewWindow,
    request: Request<'_>,
    bridge: State<'_, Bridge>,
) -> Result<Reading<Value>, BridgeError> {
    let RevisionsArgs {
        document_id,
        cursor,
    } = accept(&window, &request)?;
    let query = cursor_query(cursor.as_deref())?;
    read(
        &bridge,
        format!("/v1/documents/{document_id}/revisions{query}"),
    )
    .await
}

/// The bytes of one exact revision; the runner refuses a different digest.
#[tauri::command]
pub(super) async fn revision_content_get(
    window: WebviewWindow,
    request: Request<'_>,
    bridge: State<'_, Bridge>,
) -> Result<Reading<Value>, BridgeError> {
    let ContentArgs {
        document_id,
        revision,
        sha256,
    } = accept(&window, &request)?;
    if sha256.len() != 64 || !sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(BridgeError::rejected(
            "invalid_request",
            "The revision digest is not valid.",
        ));
    }
    read(
        &bridge,
        format!("/v1/documents/{document_id}/revisions/{revision}/content?sha256={sha256}"),
    )
    .await
}

#[tauri::command]
pub(super) async fn edges_list(
    window: WebviewWindow,
    request: Request<'_>,
    bridge: State<'_, Bridge>,
) -> Result<Reading<Value>, BridgeError> {
    let DocumentArgs { document_id } = accept(&window, &request)?;
    read(&bridge, format!("/v1/documents/{document_id}/edges")).await
}
