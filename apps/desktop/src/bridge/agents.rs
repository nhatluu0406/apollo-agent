//! Minimal agent setup for reviewed reports (WF1.2c). One explicit owner action creates the
//! Writer and Reviewer profiles on the Codex CLI that is already signed in on this PC, approves
//! the Codex destination for the chosen project and checks both. Both new profiles pin the one
//! model R1 qualifies, so the CLI's configured default never runs; they differ in profile, label
//! and step instructions, not model (workflows §6.1a). A profile that already exists is never
//! changed. Checking runs only the adapter's read-only readiness probe; no model turn starts.

use apollo_client::connect::ApiClient;
use apollo_client::ClientError;
use apollo_core::execution::{
    AdapterKind, ProfileStatus, PutDestinationApproval, PutExecutionProfile,
};
use apollo_core::wire::DataEnvelope;
use serde::Deserialize;
use serde_json::{json, Value};
use tauri::ipc::Request;
use tauri::{State, WebviewWindow};

use super::{accept, dispatch, require_feature, Bridge, BridgeError, Kind, Reading};

const FEATURE: &str = "reviewed_report";
/// The two profiles setup creates, with the role labels the composer preselects by.
const ROLES: [(&str, &str, &str); 2] = [
    ("writer", "Writer", "Codex writer"),
    ("reviewer", "Reviewer", "Codex reviewer"),
];
/// The model both setup profiles pin: the one the reviewed `cli:codex` entry qualifies (§4.3.9a).
pub(super) const SETUP_MODEL: &str = "gpt-6-luna";
const NOTE: &str = "Approved in Apollo agent setup for reviewed reports";

fn supported(state: &super::BridgeState) -> Result<(), BridgeError> {
    require_feature(state, FEATURE)
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SetupArgs {
    project_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CheckArgs {
    profile_ids: Vec<String>,
}

/// One probed profile: its readiness and why it is not ready, never its account identity.
fn checked_entry(id: &str, status: &ProfileStatus) -> Value {
    json!({
        "profile_id": id,
        "readiness_state": status.readiness_state,
        "capability_state": status.capability_state,
        "sign_in_state": status.sign_in_state,
    })
}

/// Creates the missing Codex Writer and Reviewer, approves the Codex destination for
/// `project_id`, and checks both. Returns each profile's readiness state.
async fn setup(client: ApiClient, project_id: String) -> Result<DataEnvelope<Value>, ClientError> {
    let existing = client.list_execution_profiles().await?.data.items;
    let mut created = Vec::new();
    for (id, role, name) in ROLES {
        if existing.iter().any(|item| item.profile.profile_id == id) {
            continue;
        }
        client
            .put_execution_profile(
                id,
                &PutExecutionProfile {
                    adapter_kind: AdapterKind::CliCodex,
                    display_name: Some(name.to_string()),
                    role_label: Some(role.to_string()),
                    connection_id: None,
                    requested_model: Some(SETUP_MODEL.to_string()),
                    budget_scope: None,
                    bounds: None,
                    enabled: None,
                },
            )
            .await?;
        created.push(id);
    }
    client
        .set_destination_approval(
            &project_id,
            AdapterKind::CliCodex.canonical_destination(),
            &PutDestinationApproval {
                approved: true,
                data_controls_note: Some(NOTE.to_string()),
            },
        )
        .await?;
    let mut checked = Vec::new();
    for (id, _, _) in ROLES {
        let status = client.probe_profile(id).await?.data;
        checked.push(checked_entry(id, &status));
    }
    Ok(DataEnvelope {
        data: json!({ "created": created, "profiles": checked }),
    })
}

#[tauri::command]
pub(super) async fn agents_setup(
    window: WebviewWindow,
    request: Request<'_>,
    bridge: State<'_, Bridge>,
) -> Result<Reading<Value>, BridgeError> {
    let SetupArgs { project_id } = accept(&window, &request)?;
    if !valid_id(&project_id) {
        return Err(BridgeError::rejected(
            "invalid_request",
            "The project is not valid.",
        ));
    }
    let send = |client: ApiClient, ()| setup(client, project_id);
    dispatch(&bridge, Kind::Mutation, supported, send).await
}

/// Checks the readiness of up to eight profiles again, in order. No model turn starts.
#[tauri::command]
pub(super) async fn profiles_check(
    window: WebviewWindow,
    request: Request<'_>,
    bridge: State<'_, Bridge>,
) -> Result<Reading<Value>, BridgeError> {
    let CheckArgs { profile_ids } = accept(&window, &request)?;
    if profile_ids.is_empty() || profile_ids.len() > 8 || !profile_ids.iter().all(|id| valid_id(id))
    {
        return Err(BridgeError::rejected(
            "invalid_request",
            "The profiles are not valid.",
        ));
    }
    let send = |client: ApiClient, ()| async move {
        let mut checked = Vec::new();
        for id in &profile_ids {
            let status = client.probe_profile(id).await?.data;
            checked.push(checked_entry(id, &status));
        }
        Ok(DataEnvelope {
            data: json!({ "profiles": checked }),
        })
    };
    dispatch(&bridge, Kind::Mutation, supported, send).await
}
