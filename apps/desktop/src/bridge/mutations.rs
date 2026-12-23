//! Native pickers, intent custody and scoped mutations (contract 4.2 to 4.4).

use std::time::Instant;

use apollo_client::connect::ApiClient;
use apollo_core::wire::{DecisionReceipt, DecisionResponse, GrantRevocation, Snapshot};
use serde::Deserialize;
use tauri::ipc::Request;
use tauri::{State, WebviewWindow, Wry};
use tauri_plugin_dialog::{DialogExt, FileDialogBuilder, FilePath};
use tokio::sync::{oneshot, watch};
use uuid::Uuid;

use super::custody::{
    pick_expired, Claim, IntentArgs, IntentResult, IntentView, Outcome, Pick, PickTarget,
};
use super::{
    accept, require_feature, service_commands, unavailable_message, Bridge, BridgeError,
    Disposition, Link, NoArgs, OpaqueId, ProjectArgs, Reading, RunArgs, SourceArgs,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct IntentIdArgs {
    intent_id: Uuid,
}

/// Stricter than the wire type, which ignores an option sent with `deny`.
#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Response {
    Select { option_id: OpaqueId },
    Deny {},
}

impl Response {
    fn wire(self) -> DecisionResponse {
        match self {
            Self::Select { option_id } => DecisionResponse::Select {
                action: "select".into(),
                option_id: option_id.0,
            },
            Self::Deny {} => DecisionResponse::Deny {
                action: "deny".into(),
            },
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct DecisionArgs {
    run_id: Uuid,
    decision_id: Uuid,
    response: Response,
}

// These carry no idempotency key. The target itself makes an explicit repeat safe.
service_commands! { Mutation;
    run_stop(client, args: RunArgs) -> Snapshot { client.stop_run(args.run_id) }
    decision_answer(client, args: DecisionArgs) -> DecisionReceipt {
        client.decide(args.run_id, args.decision_id, &args.response.wire())
    }
    project_revoke(client, args: ProjectArgs) -> GrantRevocation {
        client.revoke_project(&args.project_id.0)
    }
    source_revoke(client, args: SourceArgs) -> GrantRevocation {
        client.revoke_source(&args.project_id.0, &args.source_id.0)
    }
}

/// What a folder pick serves (documents contract 8.2). A pick serves only its purpose.
#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum Purpose {
    Project,
    Workspace,
    BackupDestination,
    BackupSource,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PickFolderArgs {
    purpose: Option<Purpose>,
}

/// `null` when the owner cancels the dialog.
#[tauri::command]
pub(super) async fn pick_folder(
    window: WebviewWindow,
    request: Request<'_>,
    bridge: State<'_, Bridge>,
) -> Result<Option<Pick>, BridgeError> {
    let PickFolderArgs { purpose } = accept(&window, &request)?;
    if !matches!(purpose, None | Some(Purpose::Project)) {
        require_feature(&bridge.state(), "workspace")?;
    }
    let (target, title) = match purpose.unwrap_or(Purpose::Project) {
        Purpose::Project => (PickTarget::ProjectFolder, "Choose a project folder"),
        Purpose::Workspace => (PickTarget::WorkspaceFolder, "Choose a workspace folder"),
        Purpose::BackupDestination => (PickTarget::BackupDestination, "Choose a backup folder"),
        Purpose::BackupSource => (PickTarget::BackupSource, "Choose a backup to restore"),
    };
    let picks = choose(&window, &bridge, target, |dialog, chosen| {
        dialog
            .set_title(title)
            .pick_folder(|path| drop(chosen.send(path.into_iter().collect())));
    });
    Ok(picks.await?.pop())
}

#[tauri::command]
pub(super) async fn pick_sources(
    window: WebviewWindow,
    request: Request<'_>,
    bridge: State<'_, Bridge>,
) -> Result<Vec<Pick>, BridgeError> {
    let ProjectArgs { project_id } = accept(&window, &request)?;
    let target = PickTarget::SourceFile {
        project_id: project_id.0,
    };
    choose(&window, &bridge, target, |dialog, chosen| {
        dialog
            .set_title("Choose Markdown sources")
            .add_filter("Markdown", &["md", "markdown"])
            .pick_files(|paths| drop(chosen.send(paths.unwrap_or_default())));
    })
    .await
}

/// Show one native dialog and keep the chosen paths on this side of the bridge.
async fn choose(
    window: &WebviewWindow,
    bridge: &Bridge,
    target: PickTarget,
    open: impl FnOnce(FileDialogBuilder<Wry>, oneshot::Sender<Vec<FilePath>>),
) -> Result<Vec<Pick>, BridgeError> {
    let Ok(_only_dialog) = bridge.dialog.try_lock() else {
        let message = "A file dialog is already open.";
        return Err(BridgeError::rejected("invalid_request", message));
    };
    let profile_id = bridge.state().attached.profile_id;
    let (sender, chosen) = oneshot::channel();
    open(window.dialog().file().set_parent(window), sender);
    let chosen = chosen.await.unwrap_or_default().into_iter();
    let paths = chosen.filter_map(|path| path.into_path().ok()).collect();
    let mut state = bridge.state();
    // The owner chose for the profile on screen when the dialog opened.
    if state.attached.profile_id != profile_id {
        return Err(pick_expired());
    }
    let (now, lifetime) = (Instant::now(), bridge.pick_lifetime);
    state.custody.add_picks(&target, paths, now, lifetime)
}

#[tauri::command]
pub(super) async fn intent_create(
    window: WebviewWindow,
    request: Request<'_>,
    bridge: State<'_, Bridge>,
) -> Result<IntentView, BridgeError> {
    let args: IntentArgs = accept(&window, &request)?;
    let mut state = bridge.state();
    if let Some(feature) = args.feature() {
        require_feature(&state, feature)?;
    }
    let limit = state.attached.max_request_bytes;
    state.custody.create(args, limit, Instant::now())
}

#[tauri::command]
pub(super) async fn intent_list(
    window: WebviewWindow,
    request: Request<'_>,
    bridge: State<'_, Bridge>,
) -> Result<Vec<IntentView>, BridgeError> {
    let NoArgs {} = accept(&window, &request)?;
    Ok(bridge.state().custody.list())
}

#[tauri::command]
pub(super) async fn intent_discard(
    window: WebviewWindow,
    request: Request<'_>,
    bridge: State<'_, Bridge>,
) -> Result<(), BridgeError> {
    let IntentIdArgs { intent_id } = accept(&window, &request)?;
    bridge.state().custody.discard(intent_id)
}

#[tauri::command]
pub(super) async fn intent_send(
    window: WebviewWindow,
    request: Request<'_>,
    bridge: State<'_, Bridge>,
) -> Result<IntentResult, BridgeError> {
    let IntentIdArgs { intent_id } = accept(&window, &request)?;
    // One lock covers the claim and the client, so the request goes to the profile that owns the
    // intent. The lock ends here, before any I/O.
    let (claim, attached) = {
        let mut state = bridge.state();
        if matches!(state.link, Link::Stopping) {
            return Err(super::runner::stopping());
        }
        if let Some(feature) = state.custody.feature_of(intent_id) {
            require_feature(&state, feature)?;
        }
        (state.custody.begin(intent_id)?, state.attached.clone())
    };
    let attempt = match claim {
        Claim::Finished(result) => return Ok(result),
        Claim::Join(mut shared) => {
            let result = shared.wait_for(Option::is_some).await;
            let result = result.ok().and_then(|result| result.clone());
            return Ok(result.unwrap_or_else(|| unconfirmed(attached.g, intent_id)));
        }
        Claim::Start(attempt) => attempt,
    };
    let mut settlement = Settlement {
        bridge: &bridge,
        done: attempt.done,
        result: unconfirmed(attached.g, intent_id),
    };
    let client: &ApiClient = &attached.client;
    settlement.result.outcome = match attempt.payload.send(client, &attempt.key).await {
        Ok(data) => {
            bridge.observe(&attached, None);
            Outcome::Settled { data }
        }
        Err(err) => {
            let mut error = BridgeError::from_mutation(&err, &client.discovery());
            bridge.observe(&attached, Some(&error));
            // A refusal of the connection says nothing about an earlier send of the same key.
            if attempt.replay && unavailable_message(&error.code).is_some() {
                error.disposition = Disposition::Unknown;
            }
            match error.disposition {
                Disposition::Unknown => Outcome::Unknown { error },
                _ => Outcome::Rejected { error },
            }
        }
    };
    let settled = matches!(settlement.result.outcome, Outcome::Settled { .. });
    let result = settlement.result.clone();
    drop(settlement);
    if settled {
        bridge.mutation_acknowledged();
    }
    Ok(result)
}

/// Records the result and wakes the joined callers, also when the request task ends early.
struct Settlement<'a> {
    bridge: &'a Bridge,
    done: watch::Sender<Option<IntentResult>>,
    result: IntentResult,
}

impl Drop for Settlement<'_> {
    fn drop(&mut self) {
        self.bridge.state().custody.finish(&self.result);
        self.done.send_replace(Some(self.result.clone()));
    }
}

fn unconfirmed(g: u64, intent_id: Uuid) -> IntentResult {
    let error = BridgeError::unconfirmed("transport_interrupted");
    IntentResult {
        g,
        intent_id,
        outcome: Outcome::Unknown { error },
    }
}
