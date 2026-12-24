// Typed access to the Rust bridge (docs/desktop-bridge-contract.md section 4.2).
// The renderer sees no bearer, certificate, discovery path, port or PID. Every command is
// allowlisted in capabilities/desktop-core.json and checked again in Rust.

const internals = () => window.__TAURI_INTERNALS__;

/** A `BridgeError {code, message, details, disposition}` or a local stand-in with the same shape. */
export class BridgeError extends Error {
  constructor(value) {
    const known = value && typeof value === "object" && typeof value.code === "string";
    super(known && typeof value.message === "string" ? value.message : "");
    this.code = known ? value.code : "internal_error";
    this.details = known ? value.details ?? null : null;
    this.disposition = known ? value.disposition ?? "rejected" : "unavailable";
  }
}

async function call(command, args = {}) {
  try {
    return await internals().invoke(command, args);
  } catch (error) {
    throw new BridgeError(error);
  }
}

/** Register a bridge event handler. Returns a promise of the listener id. */
export function listen(event, handler) {
  const callback = internals().transformCallback((message) => handler(message.payload));
  return internals().invoke("plugin:event|listen", { event, target: { kind: "Any" }, handler: callback });
}

export const ATTACH_EVENT = "apollo://attach";
export const SUMMARIES_EVENT = "apollo://summaries";
export const WATCH_EVENT = "apollo://watch";

export const bridge = {
  attachGet: () => call("attach_get"),
  attachRetry: () => call("attach_retry"),
  runnerStart: () => call("runner_start"),
  /** `RunnerStopResult {outcome, exit_status?, attach}` for the named instance (contract 3.3). */
  runnerStop: (instanceId) => call("runner_stop", { instance_id: instanceId }),
  statusGet: () => call("status_get"),
  /** The shared diagnostics preference and the observed log files (contract 4.7). */
  diagnosticsGet: () => call("diagnostics_get"),
  /** Resolves with the confirmed state only, after neither writer can append under the old one. */
  diagnosticsSet: (enabled) => call("diagnostics_set", { enabled }),
  /** The support summary text: versions, states, identifiers and codes. */
  diagnosticsCopy: () => call("diagnostics_copy"),
  /** First page of run summaries in the given states. */
  runSummariesList: (states) => call("run_summaries_list", { state: states }),
  /** One summary page. `args` are the `run_summaries_list` filters. */
  runSummariesQuery: (args) => call("run_summaries_list", args),
  runSummaryGet: (runId) => call("run_summary_get", { run_id: runId }),
  /** A reviewed report step receipt (`write` or `review`); `not_found` before dispatch. */
  runStepGet: (runId, step) => call("run_step_get", { run_id: runId, step }),
  /** Active execution profiles with readiness freshness (execution 1.3a). */
  profilesList: () => call("profiles_list"),
  /** The renderer reports which polled surfaces are visible (contract 4.5). */
  surfacesSet: (surfaces, visible) => call("surfaces_set", { surfaces, visible }),
  /** Follow one run. The bridge emits its snapshot and events on `WATCH_EVENT`. */
  watchOpen: (runId) => call("watch_open", { run_id: runId }),
  watchClose: (runId) => call("watch_close", { run_id: runId }),
  /** The exact snapshot, for its watch cursor. */
  runGet: (runId) => call("run_get", { run_id: runId }),
  /** Ask the runner to stop this attempt. Repeating it is safe. */
  runStop: (runId) => call("run_stop", { run_id: runId }),
  /** The report or evidence `Content` of one attempt, authorized by the runner on each read. */
  artifactGet: (runId, refId) => call("artifact_get", { run_id: runId, ref_id: refId }),
  evidenceGet: (runId, refId) => call("evidence_get", { run_id: runId, ref_id: refId }),
  /** `response` is `{action: "select", option_id}` or `{action: "deny"}`. */
  decisionAnswer: (runId, decisionId, response) => call("decision_answer", { run_id: runId, decision_id: decisionId, response }),
  projectsList: () => call("projects_list"),
  sourcesList: (projectId) => call("sources_list", { project_id: projectId }),
  /** Revoke the read grant of one note. It carries no key; repeating it is safe. */
  sourceRevoke: (projectId, sourceId) => call("source_revoke", { project_id: projectId, source_id: sourceId }),
  /** `Pick` or `null` when the owner cancels. A purpose other than a project folder binds the pick to it. */
  pickFolder: (purpose) => call("pick_folder", purpose ? { purpose } : {}),
  /** `Pick[]`, empty when the owner cancels. */
  pickSources: (projectId) => call("pick_sources", { project_id: projectId }),
  /** Workspace commands (documents contract 8.2). Only an attached runner that advertises `features.workspace` receives them. */
  workspaceGet: () => call("workspace_get"),
  workspaceCheck: (target) => call("workspace_check", { target }),
  workspaceBackupPlan: (pickId) => call("workspace_backup_plan", { pick_id: pickId }),
  profileBackupPlan: (pickId, includeWorkspace) => call("profile_backup_plan", { pick_id: pickId, include_workspace: includeWorkspace }),
  profileBackupGet: (operationId) => call("profile_backup_get", { operation_id: operationId }),
  workspaceOperationGet: (operationId) => call("workspace_operation_get", { operation_id: operationId }),
  workspaceOperationCancel: (operationId) => call("workspace_operation_cancel", { operation_id: operationId }),
  /** Document reads (documents contract 8.1). Offered only when the runner advertises `features.documents`. */
  collectionsList: () => call("collections_list"),
  documentsList: (collectionId, cursor) => call("documents_list", cursor ? { collection_id: collectionId, cursor } : { collection_id: collectionId }),
  documentGet: (documentId) => call("document_get", { document_id: documentId }),
  revisionsList: (documentId, cursor) => call("revisions_list", cursor ? { document_id: documentId, cursor } : { document_id: documentId }),
  /** The bytes of one exact revision. `sha256` makes the service refuse a different digest. */
  revisionContent: (documentId, revision, sha256) => call("revision_content_get", { document_id: documentId, revision, sha256 }),
  edgesList: (documentId) => call("edges_list", { document_id: documentId }),
  /** WF1.2c: create the missing Codex Writer and Reviewer, approve Codex for the project and check both. */
  agentsSetup: (projectId) => call("agents_setup", { project_id: projectId }),
  profilesCheck: (profileIds) => call("profiles_check", { profile_ids: profileIds }),
  intentCreate: (kind, payload) => call("intent_create", { kind, payload }),
  intentSend: (intentId) => call("intent_send", { intent_id: intentId }),
  intentList: () => call("intent_list"),
  intentDiscard: (intentId) => call("intent_discard", { intent_id: intentId }),
};
