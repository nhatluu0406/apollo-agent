//! Workspace commands (bridge contract 4.8, documents contract 8.2). The renderer calls them only
//! when the attached runner advertises `features.workspace`. Paths come only from picks.

use std::time::Instant;

use apollo_client::connect::ApiClient;
use serde::Deserialize;
use serde_json::{json, Value};
use tauri::ipc::Request;
use tauri::{State, WebviewWindow};
use uuid::Uuid;

use super::custody::{PickTarget, TargetArg};
use super::{accept, dispatch, require_feature, Bridge, BridgeError, Kind, NoArgs, Reading};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct OperationArgs {
    operation_id: Uuid,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CheckArgs {
    target: TargetArg,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PlanArgs {
    pick_id: Uuid,
}

const FEATURE: &str = "workspace";

fn supported(state: &super::BridgeState) -> Result<(), BridgeError> {
    require_feature(state, FEATURE)
}

#[tauri::command]
pub(super) async fn workspace_get(
    window: WebviewWindow,
    request: Request<'_>,
    bridge: State<'_, Bridge>,
) -> Result<Reading<Value>, BridgeError> {
    let NoArgs {} = accept(&window, &request)?;
    let send = |client: ApiClient, ()| async move { client.documents_get("/v1/workspace").await };
    dispatch(&bridge, Kind::Read, supported, send).await
}

#[tauri::command]
pub(super) async fn workspace_operation_get(
    window: WebviewWindow,
    request: Request<'_>,
    bridge: State<'_, Bridge>,
) -> Result<Reading<Value>, BridgeError> {
    let OperationArgs { operation_id } = accept(&window, &request)?;
    let path = format!("/v1/workspace/operations/{operation_id}");
    let send = |client: ApiClient, ()| async move { client.documents_get(&path).await };
    dispatch(&bridge, Kind::Read, supported, send).await
}

/// Cancellation carries no key: repeating it is safe, and a committed operation answers
/// `operation_committed`.
#[tauri::command]
pub(super) async fn workspace_operation_cancel(
    window: WebviewWindow,
    request: Request<'_>,
    bridge: State<'_, Bridge>,
) -> Result<Reading<Value>, BridgeError> {
    let OperationArgs { operation_id } = accept(&window, &request)?;
    let path = format!("/v1/workspace/operations/{operation_id}/cancel");
    let send =
        |client: ApiClient, ()| async move { client.documents_post(&path, None, None).await };
    dispatch(&bridge, Kind::Mutation, supported, send).await
}

/// Inspects a target without changing anything.
#[tauri::command]
pub(super) async fn workspace_check(
    window: WebviewWindow,
    request: Request<'_>,
    bridge: State<'_, Bridge>,
) -> Result<Reading<Value>, BridgeError> {
    let CheckArgs { target } = accept(&window, &request)?;
    let prepare = |state: &super::BridgeState| {
        supported(state)?;
        let (target, _) = state.custody.workspace_target(&target, Instant::now())?;
        Ok(json!({ "target": target }))
    };
    let send = |client: ApiClient, body: Value| async move {
        client
            .documents_post("/v1/workspace/check", None, Some(&body))
            .await
    };
    dispatch(&bridge, Kind::Read, prepare, send).await
}

/// Measures a backup into a `backup_destination` pick. The plan stores no file.
#[tauri::command]
pub(super) async fn workspace_backup_plan(
    window: WebviewWindow,
    request: Request<'_>,
    bridge: State<'_, Bridge>,
) -> Result<Reading<Value>, BridgeError> {
    let PlanArgs { pick_id } = accept(&window, &request)?;
    let prepare = |state: &super::BridgeState| {
        supported(state)?;
        let target = PickTarget::BackupDestination;
        let (root, _) = state.custody.pick_path(pick_id, &target, Instant::now())?;
        Ok(json!({ "destination_root": root }))
    };
    let send = |client: ApiClient, body: Value| async move {
        client
            .documents_post("/v1/workspace/backup-plans", None, Some(&body))
            .await
    };
    dispatch(&bridge, Kind::Read, prepare, send).await
}
