//! Picks and mutation intents of the attached profile (contract 4.3 and 4.4).
//!
//! Everything here stays in memory and belongs to one profile. Callers hold the bridge lock only for
//! these synchronous steps, never across a dialog or a request.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use apollo_client::connect::ApiClient;
use apollo_client::ClientError;
use apollo_core::admission::{validate_submit, validate_submit_with_limit};
use apollo_core::provisioning::{validate_register_project, validate_register_source};
use apollo_core::sources::validate_markdown_extension;
use apollo_core::wire::{RegisterProject, RegisterSource, Submit};
use apollo_core::workflows::{ReviewedReportSelection, WorkflowSelection, MAX_WORKFLOW_SOURCES};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::watch;
use uuid::Uuid;

use super::{BridgeError, OpaqueId, RunArgs};

pub(super) const PICK_LIFETIME: Duration = Duration::from_secs(10 * 60);
const MAX_OPEN_INTENTS: usize = 32;
/// Receipts the renderer has not discarded yet. The oldest one leaves first.
const MAX_SETTLED_INTENTS: usize = 32;

/// What the owner was asked to choose. A pick serves only that kind of registration.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum PickTarget {
    ProjectFolder,
    SourceFile {
        project_id: String,
    },
    /// Documents contract 8.2 purposes of `pick_folder`.
    WorkspaceFolder,
    BackupDestination,
    BackupSource,
}

/// A workspace target as the renderer names it: never a path (documents contract 8.2).
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum TargetArg {
    PortableDefault {},
    External { pick_id: Uuid },
}

#[derive(Deserialize, Serialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub(super) enum SelectMode {
    Create,
    Reuse,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SelectPayload {
    target: TargetArg,
    mode: SelectMode,
    expected_binding_rev: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct LocatePayload {
    pick_id: Uuid,
    expected_binding_rev: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RelocatePayload {
    target: TargetArg,
    expected_binding_rev: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RestorePayload {
    backup_pick_id: Uuid,
    target: TargetArg,
    expected_binding_rev: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct BackupPayload {
    plan_id: Uuid,
    reviewed_bytes: Option<u64>,
}

/// The renderer's view of one chosen path. Registration refers to it by `pick_id`.
#[derive(Debug, Serialize)]
pub struct Pick {
    pick_id: Uuid,
    display_name: String,
    display_path: String,
}

struct PickRecord {
    target: PickTarget,
    path: String,
    display_name: String,
    expires: Instant,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SubmitPayload {
    project_id: OpaqueId,
    goal: String,
    source_ids: Vec<OpaqueId>,
}

/// A reviewed report request (workflows contract 4): the submit fields and the selection.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ReportPayload {
    project_id: OpaqueId,
    goal: String,
    source_ids: Vec<OpaqueId>,
    workflow: ReviewedReportSelection,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ProjectPayload {
    project_id: OpaqueId,
    pick_id: Uuid,
    grant_read: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SourcePayload {
    project_id: OpaqueId,
    source_id: OpaqueId,
    pick_id: Uuid,
    grant_read: bool,
}

/// Arguments of `intent_create`.
#[derive(Deserialize)]
#[serde(
    tag = "kind",
    content = "payload",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub(super) enum IntentArgs {
    Submit(SubmitPayload),
    SubmitReport(ReportPayload),
    Retry(RunArgs),
    RegisterProject(ProjectPayload),
    RegisterSource(SourcePayload),
    WorkspaceSelect(SelectPayload),
    WorkspaceLocate(LocatePayload),
    WorkspaceRelocate(RelocatePayload),
    WorkspaceRestore(RestorePayload),
    WorkspaceBackup(BackupPayload),
    ProfileBackup(BackupPayload),
}

impl IntentArgs {
    /// The capability a kind needs from the attached runner, beyond the Core routes.
    pub(super) fn feature(&self) -> Option<&'static str> {
        match self {
            Self::WorkspaceSelect(_)
            | Self::WorkspaceLocate(_)
            | Self::WorkspaceRelocate(_)
            | Self::WorkspaceRestore(_)
            | Self::WorkspaceBackup(_) => Some("workspace"),
            Self::ProfileBackup(_) => Some(super::profile_backup::FEATURE),
            Self::SubmitReport(_) => Some("reviewed_report"),
            _ => None,
        }
    }
}

/// The exact request of an intent. It never changes after creation.
pub(super) enum Payload {
    Submit(Submit),
    SubmitReport(Submit, WorkflowSelection),
    Retry(Uuid),
    RegisterProject(RegisterProject),
    RegisterSource(String, RegisterSource),
    /// A documents contract 8.1 mutation: its kind, route and body with every pick resolved.
    Workspace {
        kind: &'static str,
        route: &'static str,
        body: Value,
    },
}

impl Payload {
    fn kind(&self) -> &'static str {
        match self {
            Self::Submit(_) => "submit",
            Self::SubmitReport(..) => "submit_report",
            Self::Retry(_) => "retry",
            Self::RegisterProject(_) => "register_project",
            Self::RegisterSource(..) => "register_source",
            Self::Workspace { kind, .. } => kind,
        }
    }

    fn body_len(&self) -> usize {
        let body = match self {
            Self::Submit(body) => serde_json::to_vec(body),
            Self::SubmitReport(body, workflow) => {
                serde_json::to_vec(&json!({ "submit": body, "workflow": workflow }))
            }
            Self::Retry(_) => return 0,
            Self::RegisterProject(body) => serde_json::to_vec(body),
            Self::RegisterSource(_, body) => serde_json::to_vec(body),
            Self::Workspace { body, .. } => serde_json::to_vec(body),
        };
        body.map_or(usize::MAX, |body| body.len())
    }

    /// Send one request and return the service `data`.
    pub(super) async fn send(&self, client: &ApiClient, key: &str) -> Result<Value, ClientError> {
        Ok(match self {
            Self::Submit(body) => json!(client.submit_task(key, body).await?.data),
            Self::SubmitReport(body, workflow) => {
                json!(client.submit_task_workflow(key, body, workflow).await?.data)
            }
            Self::Retry(run_id) => json!(client.retry_run(*run_id, key).await?.data),
            Self::RegisterProject(body) => json!(client.register_project(key, body).await?.data),
            Self::RegisterSource(project_id, body) => {
                json!(client.register_source(project_id, key, body).await?.data)
            }
            Self::Workspace { route, body, .. } => {
                client
                    .documents_post(route, Some(key), Some(body))
                    .await?
                    .data
            }
        })
    }
}

/// Result of one send, shared by every caller that asked for it.
#[derive(Debug, Clone, Serialize)]
pub struct IntentResult {
    pub(super) g: u64,
    pub(super) intent_id: Uuid,
    #[serde(flatten)]
    pub(super) outcome: Outcome,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub(super) enum Outcome {
    Settled { data: Value },
    Rejected { error: BridgeError },
    Unknown { error: BridgeError },
}

pub(super) type SharedResult = watch::Receiver<Option<IntentResult>>;

enum IntentState {
    Ready,
    Sending(SharedResult),
    Unknown,
    Settled(IntentResult),
}

struct Intent {
    intent_id: Uuid,
    key: String,
    payload: Arc<Payload>,
    summary: Value,
    state: IntentState,
}

/// The renderer's view of an intent. It has no key and no path.
#[derive(Debug, Serialize)]
pub struct IntentView {
    intent_id: Uuid,
    kind: &'static str,
    state: &'static str,
    summary: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<IntentResult>,
}

impl Intent {
    fn is_settled(&self) -> bool {
        matches!(self.state, IntentState::Settled(_))
    }

    fn view(&self) -> IntentView {
        let (state, result) = match &self.state {
            IntentState::Ready => ("ready", None),
            IntentState::Sending(_) => ("sending", None),
            IntentState::Unknown => ("unknown", None),
            IntentState::Settled(result) => ("settled", Some(result.clone())),
        };
        IntentView {
            intent_id: self.intent_id,
            kind: self.payload.kind(),
            state,
            summary: self.summary.clone(),
            result,
        }
    }
}

/// What a caller of `intent_send` has to do.
pub(super) enum Claim {
    /// This caller owns the one request.
    Start(Attempt),
    /// Another caller's request is in flight. Share its result.
    Join(SharedResult),
    /// The receipt is already here.
    Finished(IntentResult),
}

pub(super) struct Attempt {
    pub(super) key: String,
    pub(super) payload: Arc<Payload>,
    /// An earlier send of this intent has an uncertain result.
    pub(super) replay: bool,
    pub(super) done: watch::Sender<Option<IntentResult>>,
}

#[derive(Default)]
pub(super) struct Custody {
    picks: HashMap<Uuid, PickRecord>,
    intents: Vec<Intent>,
}

impl Custody {
    pub(super) fn add_picks(
        &mut self,
        target: &PickTarget,
        paths: Vec<PathBuf>,
        now: Instant,
        lifetime: Duration,
    ) -> Result<Vec<Pick>, BridgeError> {
        self.picks.retain(|_, pick| now < pick.expires);
        let mut chosen = Vec::with_capacity(paths.len());
        for path in paths {
            let Some(text) = path.to_str().map(str::to_string) else {
                return Err(invalid("The chosen name is not valid Unicode text."));
            };
            if matches!(target, PickTarget::SourceFile { .. })
                && validate_markdown_extension(&path).is_err()
            {
                return Err(invalid("Choose Markdown files only (.md or .markdown)."));
            }
            // A drive root has no file name.
            let display_name = path
                .file_name()
                .map_or_else(|| text.clone(), |name| name.to_string_lossy().into_owned());
            let pick = Pick {
                pick_id: Uuid::new_v4(),
                display_name: display_name.clone(),
                display_path: hide_home(&path),
            };
            let record = PickRecord {
                target: target.clone(),
                path: text,
                display_name,
                expires: now + lifetime,
            };
            chosen.push((pick, record));
        }
        Ok(chosen
            .into_iter()
            .map(|(pick, record)| {
                self.picks.insert(pick.pick_id, record);
                pick
            })
            .collect())
    }

    /// The path of a pick made for `target`, and its display name.
    pub(super) fn pick_path(
        &self,
        pick_id: Uuid,
        target: &PickTarget,
        now: Instant,
    ) -> Result<(String, String), BridgeError> {
        let pick = self.pick(pick_id, target, now)?;
        Ok((pick.path.clone(), pick.display_name.clone()))
    }

    /// The wire target and its display-safe summary. An external target needs a workspace pick.
    pub(super) fn workspace_target(
        &self,
        target: &TargetArg,
        now: Instant,
    ) -> Result<(Value, Value), BridgeError> {
        Ok(match target {
            TargetArg::PortableDefault {} => (
                json!({ "kind": "portable_default" }),
                json!({ "kind": "portable_default" }),
            ),
            TargetArg::External { pick_id } => {
                let (root, name) = self.pick_path(*pick_id, &PickTarget::WorkspaceFolder, now)?;
                (
                    json!({ "kind": "external", "root": root }),
                    json!({ "kind": "external", "display_name": name }),
                )
            }
        })
    }

    fn pick(
        &self,
        pick_id: Uuid,
        target: &PickTarget,
        now: Instant,
    ) -> Result<&PickRecord, BridgeError> {
        let pick = self.picks.get(&pick_id).filter(|pick| now < pick.expires);
        let pick = pick.ok_or_else(pick_expired)?;
        if pick.target != *target {
            return Err(invalid("This pick was made for a different purpose."));
        }
        Ok(pick)
    }

    pub(super) fn create(
        &mut self,
        args: IntentArgs,
        max_request_bytes: usize,
        now: Instant,
    ) -> Result<IntentView, BridgeError> {
        let (payload, summary) = self.bind(args, now)?;
        if payload.body_len() > max_request_bytes {
            return Err(invalid("The request is larger than the runner accepts."));
        }
        let open = self.intents.iter().filter(|intent| !intent.is_settled());
        if open.count() >= MAX_OPEN_INTENTS {
            return Err(invalid(
                "Too many unfinished actions. Send or discard one of them first.",
            ));
        }
        let intent = Intent {
            intent_id: Uuid::new_v4(),
            key: format!("d1-{}", Uuid::new_v4()),
            payload: Arc::new(payload),
            summary,
            state: IntentState::Ready,
        };
        let view = intent.view();
        self.intents.push(intent);
        Ok(view)
    }

    /// Validate with the Core rules and replace each pick with its path.
    fn bind(&self, args: IntentArgs, now: Instant) -> Result<(Payload, Value), BridgeError> {
        Ok(match args {
            IntentArgs::Submit(args) => {
                let submit = Submit {
                    project_id: args.project_id.0,
                    goal: args.goal,
                    source_ids: args.source_ids.into_iter().map(|id| id.0).collect(),
                };
                validate_submit(&submit).map_err(invalid)?;
                let summary = json!(submit);
                (Payload::Submit(submit), summary)
            }
            IntentArgs::SubmitReport(args) => {
                let submit = Submit {
                    project_id: args.project_id.0,
                    goal: args.goal,
                    source_ids: args.source_ids.into_iter().map(|id| id.0).collect(),
                };
                validate_submit_with_limit(&submit, MAX_WORKFLOW_SOURCES).map_err(invalid)?;
                args.workflow.validate().map_err(invalid)?;
                let summary = json!({
                    "project_id": submit.project_id,
                    "goal": submit.goal,
                    "source_ids": submit.source_ids,
                    "writer": args.workflow.writer.profile_id,
                    "reviewer": args.workflow.reviewer.profile_id,
                    "report_path": args.workflow.report.path,
                });
                (
                    Payload::SubmitReport(submit, WorkflowSelection::ReviewedReport(args.workflow)),
                    summary,
                )
            }
            IntentArgs::Retry(RunArgs { run_id }) => {
                (Payload::Retry(run_id), json!({ "run_id": run_id }))
            }
            IntentArgs::RegisterProject(args) => {
                let pick = self.pick(args.pick_id, &PickTarget::ProjectFolder, now)?;
                let request = RegisterProject {
                    project_id: args.project_id.0,
                    scope_root: pick.path.clone(),
                    grant_read: args.grant_read,
                };
                validate_register_project(&request).map_err(invalid)?;
                let summary =
                    json!({ "project_id": request.project_id, "display_name": pick.display_name });
                (Payload::RegisterProject(request), summary)
            }
            IntentArgs::RegisterSource(args) => {
                let project_id = args.project_id.0;
                let target = PickTarget::SourceFile {
                    project_id: project_id.clone(),
                };
                let pick = self.pick(args.pick_id, &target, now)?;
                let request = RegisterSource {
                    source_id: args.source_id.0,
                    path: pick.path.clone(),
                    grant_read: args.grant_read,
                };
                validate_register_source(&request).map_err(invalid)?;
                let summary = json!({
                    "project_id": project_id,
                    "source_id": request.source_id,
                    "display_name": pick.display_name,
                });
                (Payload::RegisterSource(project_id, request), summary)
            }
            IntentArgs::WorkspaceSelect(args) => {
                let (target, shown) = self.workspace_target(&args.target, now)?;
                let body = json!({
                    "target": target,
                    "mode": args.mode,
                    "expected_binding_rev": args.expected_binding_rev,
                });
                let summary = json!({ "target": shown, "mode": args.mode });
                workspace("workspace_select", "/v1/workspace/select", body, summary)
            }
            IntentArgs::WorkspaceLocate(args) => {
                let (root, name) =
                    self.pick_path(args.pick_id, &PickTarget::WorkspaceFolder, now)?;
                let body =
                    json!({ "root": root, "expected_binding_rev": args.expected_binding_rev });
                let summary = json!({ "display_name": name });
                workspace("workspace_locate", "/v1/workspace/locate", body, summary)
            }
            IntentArgs::WorkspaceRelocate(args) => {
                let (target, shown) = self.workspace_target(&args.target, now)?;
                let body =
                    json!({ "target": target, "expected_binding_rev": args.expected_binding_rev });
                let summary = json!({ "target": shown });
                workspace(
                    "workspace_relocate",
                    "/v1/workspace/relocate",
                    body,
                    summary,
                )
            }
            IntentArgs::WorkspaceRestore(args) => {
                let (backup, backup_name) =
                    self.pick_path(args.backup_pick_id, &PickTarget::BackupSource, now)?;
                let (target, shown) = self.workspace_target(&args.target, now)?;
                let body = json!({
                    "backup_root": backup,
                    "target": target,
                    "expected_binding_rev": args.expected_binding_rev,
                });
                let summary = json!({ "backup": backup_name, "target": shown });
                workspace("workspace_restore", "/v1/workspace/restore", body, summary)
            }
            IntentArgs::WorkspaceBackup(args) => {
                let mut body = json!({ "plan_id": args.plan_id });
                if let Some(bytes) = args.reviewed_bytes {
                    body["reviewed_bytes"] = json!(bytes);
                }
                let summary = json!({ "plan_id": args.plan_id });
                workspace("workspace_backup", "/v1/workspace/backups", body, summary)
            }
            IntentArgs::ProfileBackup(args) => {
                let mut body = json!({ "plan_id": args.plan_id });
                if let Some(bytes) = args.reviewed_bytes {
                    body["reviewed_bytes"] = json!(bytes);
                }
                let summary = json!({ "plan_id": args.plan_id });
                workspace("profile_backup", "/v1/profile/backups", body, summary)
            }
        })
    }

    /// The capability the intent's kind needs, when it exists.
    pub(super) fn feature_of(&self, intent_id: Uuid) -> Option<&'static str> {
        let intent = self.intents.iter().find(|i| i.intent_id == intent_id)?;
        match *intent.payload {
            Payload::Workspace {
                kind: "profile_backup",
                ..
            } => Some(super::profile_backup::FEATURE),
            Payload::Workspace { .. } => Some("workspace"),
            Payload::SubmitReport(..) => Some("reviewed_report"),
            _ => None,
        }
    }

    pub(super) fn list(&self) -> Vec<IntentView> {
        self.intents.iter().map(Intent::view).collect()
    }

    /// Claim the one request of this intent, or find the caller that already has it.
    pub(super) fn begin(&mut self, intent_id: Uuid) -> Result<Claim, BridgeError> {
        let position = self.position(intent_id)?;
        let intent = &mut self.intents[position];
        let replay = match &intent.state {
            IntentState::Settled(result) => return Ok(Claim::Finished(result.clone())),
            IntentState::Sending(result) => return Ok(Claim::Join(result.clone())),
            IntentState::Ready => false,
            IntentState::Unknown => true,
        };
        let (done, result) = watch::channel(None);
        intent.state = IntentState::Sending(result);
        Ok(Claim::Start(Attempt {
            key: intent.key.clone(),
            payload: intent.payload.clone(),
            replay,
            done,
        }))
    }

    /// Record the result. The intent is already gone when the profile changed during the request.
    pub(super) fn finish(&mut self, result: &IntentResult) {
        let Ok(position) = self.position(result.intent_id) else {
            return;
        };
        match &result.outcome {
            Outcome::Rejected { .. } => {
                self.intents.remove(position);
            }
            Outcome::Unknown { .. } => self.intents[position].state = IntentState::Unknown,
            Outcome::Settled { .. } => {
                self.intents[position].state = IntentState::Settled(result.clone());
                let settled = self.intents.iter().filter(|intent| intent.is_settled());
                if settled.count() > MAX_SETTLED_INTENTS {
                    let oldest = self.intents.iter().position(Intent::is_settled);
                    self.intents.remove(oldest.expect("a settled intent"));
                }
            }
        }
    }

    pub(super) fn discard(&mut self, intent_id: Uuid) -> Result<(), BridgeError> {
        let position = self.position(intent_id)?;
        if matches!(self.intents[position].state, IntentState::Sending(_)) {
            return Err(invalid("This action is being sent. Wait for its result."));
        }
        self.intents.remove(position);
        Ok(())
    }

    fn position(&self, intent_id: Uuid) -> Result<usize, BridgeError> {
        let mut intents = self.intents.iter();
        let found = intents.position(|intent| intent.intent_id == intent_id);
        found.ok_or_else(|| {
            BridgeError::rejected("intent_unknown", "This action is no longer available.")
        })
    }
}

fn workspace(
    kind: &'static str,
    route: &'static str,
    body: Value,
    summary: Value,
) -> (Payload, Value) {
    (Payload::Workspace { kind, route, body }, summary)
}

pub(super) fn pick_expired() -> BridgeError {
    BridgeError::rejected("pick_expired", "Choose the folder or file again.")
}

fn invalid(message: impl std::fmt::Display) -> BridgeError {
    BridgeError::rejected("invalid_request", message.to_string())
}

/// The path as the owner recognizes it, without the Windows account folder.
fn hide_home(path: &Path) -> String {
    let home = std::env::var_os("USERPROFILE").filter(|home| !home.is_empty());
    let inside = home.and_then(|home| path.strip_prefix(home).ok());
    let shown = inside.map(|rest| Path::new("%USERPROFILE%").join(rest));
    shown.as_deref().unwrap_or(path).display().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMIT: usize = 16_384;

    fn args(value: Value) -> IntentArgs {
        serde_json::from_value(value).unwrap()
    }

    fn retry() -> IntentArgs {
        args(json!({ "kind": "retry", "payload": { "run_id": Uuid::new_v4() } }))
    }

    fn finish(custody: &mut Custody, intent_id: Uuid, outcome: Outcome) {
        custody.finish(&IntentResult {
            g: 1,
            intent_id,
            outcome,
        });
    }

    fn settle(custody: &mut Custody, intent_id: Uuid) {
        custody.begin(intent_id).unwrap();
        let data = json!({});
        finish(custody, intent_id, Outcome::Settled { data });
    }

    #[test]
    fn a_pick_expires_at_its_deadline_and_serves_only_its_target() {
        let mut custody = Custody::default();
        let now = Instant::now();
        let folder = vec![PathBuf::from(r"D:\Notes")];
        let picks = custody.add_picks(&PickTarget::ProjectFolder, folder, now, PICK_LIFETIME);
        let pick_id = picks.unwrap()[0].pick_id;
        let project = || {
            args(json!({ "kind": "register_project", "payload":
                { "project_id": "p", "pick_id": pick_id, "grant_read": true } }))
        };
        let source = args(json!({ "kind": "register_source", "payload":
            { "project_id": "p", "source_id": "s", "pick_id": pick_id, "grant_read": true } }));
        let code = |result: Result<IntentView, BridgeError>| result.err().map(|err| err.code);
        let refused = code(custody.create(source, LIMIT, now));
        assert_eq!(refused.as_deref(), Some("invalid_request"));
        let last = now + PICK_LIFETIME - Duration::from_millis(1);
        assert_eq!(code(custody.create(project(), LIMIT, last)), None);
        let late = code(custody.create(project(), LIMIT, now + PICK_LIFETIME));
        assert_eq!(late.as_deref(), Some("pick_expired"));
    }

    #[test]
    fn open_intents_are_bounded_and_receipts_do_not_block_new_ones() {
        let mut custody = Custody::default();
        let now = Instant::now();
        let mut ids = Vec::new();
        for _ in 0..MAX_OPEN_INTENTS {
            ids.push(custody.create(retry(), LIMIT, now).unwrap().intent_id);
        }
        assert!(custody.create(retry(), LIMIT, now).is_err());
        for id in ids {
            settle(&mut custody, id);
        }
        let next = custody.create(retry(), LIMIT, now).unwrap().intent_id;
        assert_eq!(custody.list().len(), MAX_SETTLED_INTENTS + 1);
        settle(&mut custody, next);
        assert_eq!(custody.list().len(), MAX_SETTLED_INTENTS);
        assert_eq!(custody.list().last().unwrap().intent_id, next);
    }

    fn report(writer: &str, sources: usize, extra: Option<(&str, Value)>) -> Value {
        let mut workflow = json!({
            "writer": { "profile_id": writer },
            "reviewer": { "profile_id": "reviewer" },
            "report": { "path": "q4.md" },
            "spend": { "max_cost_micros_usd": null, "max_total_tokens": null, "max_requests": 2 },
        });
        if let Some((key, value)) = extra {
            workflow[key] = value;
        }
        let source_ids: Vec<String> = (0..sources).map(|i| format!("s{i}")).collect();
        json!({ "kind": "submit_report", "payload": {
            "project_id": "p", "goal": "Summarize", "source_ids": source_ids, "workflow": workflow,
        } })
    }

    #[test]
    fn a_report_intent_needs_its_feature_and_a_valid_selection() {
        let mut custody = Custody::default();
        let now = Instant::now();
        let ok: IntentArgs = args(report("writer", 8, None));
        assert_eq!(ok.feature(), Some("reviewed_report"));
        let view = custody.create(ok, LIMIT, now).unwrap();
        assert_eq!(view.kind, "submit_report");
        // A send or replay rechecks the feature on the runner attached at that moment.
        assert_eq!(custody.feature_of(view.intent_id), Some("reviewed_report"));
        assert_eq!(view.summary["writer"], "writer");
        assert_eq!(view.summary["report_path"], "q4.md");
        let code = |result: Result<IntentView, BridgeError>| result.err().map(|err| err.code);
        for refused in [
            report("reviewer", 2, None),
            report("writer", 9, None),
            report("writer", 0, None),
            report("writer", 2, Some(("report", json!({ "path": "q4.txt" })))),
        ] {
            let refused = code(custody.create(args(refused), LIMIT, now));
            assert_eq!(refused.as_deref(), Some("invalid_request"));
        }
        let unknown: Result<IntentArgs, _> =
            serde_json::from_value(report("writer", 2, Some(("execution", json!({})))));
        assert!(unknown.is_err(), "unknown selection fields are refused");
    }

    #[test]
    fn a_replay_keeps_the_key_and_the_payload() {
        let mut custody = Custody::default();
        let view = custody.create(retry(), LIMIT, Instant::now()).unwrap();
        let id = view.intent_id;
        let Claim::Start(first) = custody.begin(id).unwrap() else {
            panic!("the first caller sends");
        };
        assert!(!first.replay);
        assert!(matches!(custody.begin(id).unwrap(), Claim::Join(_)));
        assert!(custody.discard(id).is_err());
        let error = BridgeError::unconfirmed("transport_interrupted");
        finish(&mut custody, id, Outcome::Unknown { error });
        let Claim::Start(second) = custody.begin(id).unwrap() else {
            panic!("an explicit repeat sends again");
        };
        assert!(second.replay);
        assert_eq!(first.key, second.key);
        assert!(Arc::ptr_eq(&first.payload, &second.payload));
    }
}
