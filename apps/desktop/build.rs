/// App commands of `src/bridge.rs`. Tauri denies any command that is not listed here and granted in
/// `capabilities/desktop-core.json` (bridge contract 4.1).
const COMMANDS: &[&str] = &[
    "status_get",
    "projects_list",
    "project_get",
    "sources_list",
    "source_get",
    "run_get",
    "run_summary_get",
    "run_step_get",
    "profiles_list",
    "run_summaries_list",
    "artifact_get",
    "evidence_get",
    "pick_folder",
    "pick_sources",
    "intent_create",
    "intent_send",
    "intent_list",
    "intent_discard",
    "run_stop",
    "decision_answer",
    "project_revoke",
    "source_revoke",
    "workspace_get",
    "workspace_check",
    "workspace_backup_plan",
    "workspace_operation_get",
    "workspace_operation_cancel",
    "collections_list",
    "documents_list",
    "document_get",
    "revisions_list",
    "revision_content_get",
    "edges_list",
    "agents_setup",
    "profiles_check",
    "profile_backup_plan",
    "profile_backup_get",
    "attach_get",
    "attach_retry",
    "runner_start",
    "runner_stop",
    "surfaces_set",
    "diagnostics_copy",
    "diagnostics_get",
    "diagnostics_set",
    "watch_open",
    "watch_close",
];

fn main() {
    tauri_build::try_build(
        tauri_build::Attributes::new()
            .app_manifest(tauri_build::AppManifest::new().commands(COMMANDS)),
    )
    .expect("tauri build metadata");
}
