//! Profile backup commands (`contracts/v1/profile-backup.md` section 8). The renderer calls them
//! only when the attached runner advertises `features.profile_backup`. The destination comes only
//! from a `backup_destination` pick; restore stays offline in the CLI.

use std::time::Instant;

use apollo_client::connect::ApiClient;
use serde::Deserialize;
use serde_json::{json, Value};
use tauri::ipc::Request;
use tauri::{State, WebviewWindow};
use uuid::Uuid;

use super::custody::PickTarget;
use super::{accept, dispatch, require_feature, Bridge, BridgeError, Kind, Reading};

pub(super) const FEATURE: &str = "profile_backup";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PlanArgs {
    pick_id: Uuid,
    include_workspace: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct OperationArgs {
    operation_id: Uuid,
}

fn supported(state: &super::BridgeState) -> Result<(), BridgeError> {
    require_feature(state, FEATURE)
}

/// Measures a profile backup into a `backup_destination` pick. The plan writes no file.
#[tauri::command]
pub(super) async fn profile_backup_plan(
    window: WebviewWindow,
    request: Request<'_>,
    bridge: State<'_, Bridge>,
) -> Result<Reading<Value>, BridgeError> {
    let PlanArgs {
        pick_id,
        include_workspace,
    } = accept(&window, &request)?;
    let prepare = |state: &super::BridgeState| {
        supported(state)?;
        let target = PickTarget::BackupDestination;
        let (root, _) = state.custody.pick_path(pick_id, &target, Instant::now())?;
        Ok(json!({ "destination_root": root, "include_workspace": include_workspace }))
    };
    let send = |client: ApiClient, body: Value| async move {
        client
            .documents_post("/v1/profile/backup-plans", None, Some(&body))
            .await
    };
    dispatch(&bridge, Kind::Read, prepare, send).await
}

#[tauri::command]
pub(super) async fn profile_backup_get(
    window: WebviewWindow,
    request: Request<'_>,
    bridge: State<'_, Bridge>,
) -> Result<Reading<Value>, BridgeError> {
    let OperationArgs { operation_id } = accept(&window, &request)?;
    let path = format!("/v1/profile/backups/{operation_id}");
    let send = |client: ApiClient, ()| async move { client.documents_get(&path).await };
    dispatch(&bridge, Kind::Read, supported, send).await
}
