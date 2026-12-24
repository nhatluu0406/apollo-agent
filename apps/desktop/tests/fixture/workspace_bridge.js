// Test-only stand-in for the workspace bridge commands (documents contract 8.2). FD1.2 adds the
// real commands and the service routes. Until then a fixture scene replaces the matching methods of
// the renderer's `bridge` object in the production page and answers with the exact `{g, data}`,
// `Pick`, `IntentView` and `IntentResult` shapes. Tauri freezes `__TAURI_INTERNALS__.invoke`, so
// the seam is the module object, which the shipped code reads at every call.
// Nothing here ships: this file lives in the test target and `scripts/frontend_verify.py` checks
// that the bundle holds none of it.
import("./js/bridge.js").then((module) => {
  if (window.__fx) return "installed";
  const { bridge, BridgeError } = module;
  const fx = (window.__fx = { calls: [], picks: [], cfg: { status: null, checks: {}, picks: [], plans: {}, operation: null, send: {} }, ours: new Map(), reads: 0 });
  const clone = (value) => (value === undefined || value === null ? value : JSON.parse(JSON.stringify(value)));
  const log = (command, args) => fx.calls.push({ command, args: clone(args) });
  const reading = (data) => Promise.resolve({ g: 1, data: clone(data) });
  const fail = (error) => Promise.reject(new BridgeError({ code: error.code, message: error.message ?? error.code, details: error.details ?? {}, disposition: error.disposition ?? "rejected" }));
  const mine = (kind) => typeof kind === "string" && (kind.startsWith("workspace_") || kind === "profile_backup" || kind === "submit_report");
  const real = { ...bridge };

  bridge.workspaceGet = () => {
    log("workspace_get");
    fx.reads += 1;
    return fx.cfg.readError ? fail(fx.cfg.readError) : reading(fx.cfg.status);
  };
  bridge.workspaceCheck = (target) => {
    log("workspace_check", { target });
    const key = target.kind === "portable_default" ? "portable_default" : target.pick_id;
    const candidate = fx.cfg.checks[key];
    return candidate ? reading(candidate) : fail({ code: "invalid_request" });
  };
  bridge.pickFolder = (purpose) => {
    if (!purpose) return real.pickFolder();
    log("pick_folder", { purpose });
    fx.picks.push(purpose);
    return Promise.resolve(fx.cfg.picks.shift() ?? null);
  };
  bridge.workspaceBackupPlan = (pickId) => {
    log("workspace_backup_plan", { pick_id: pickId });
    return fx.cfg.plans[pickId] ? reading(fx.cfg.plans[pickId]) : fail({ code: "invalid_request" });
  };
  bridge.profileBackupPlan = (pickId, include) => {
    log("profile_backup_plan", { pick_id: pickId, include_workspace: include });
    const plan = fx.cfg.pbPlans?.[pickId]?.[include ? "with" : "without"];
    return plan ? reading(plan) : fail({ code: "invalid_request" });
  };
  bridge.profileBackupGet = (operationId) => {
    log("profile_backup_get", { operation_id: operationId });
    const queue = fx.cfg.pbOps ?? [];
    const op = queue.length > 1 ? queue.shift() : queue[0];
    return op ? reading(op) : fail({ code: "not_found" });
  };
  bridge.profilesList = () => {
    log("profiles_list");
    if (fx.cfg.profilesError) return fail(fx.cfg.profilesError);
    return fx.cfg.profiles ? reading({ items: fx.cfg.profiles }) : fail({ code: "capability_unavailable" });
  };
  // WF1.2c: setup and check report what the probe saw; `agentsProfiles` is the list afterwards.
  const probed = (name, args) => {
    log(name, args);
    if (fx.cfg.agentsError) return fail(fx.cfg.agentsError);
    if (fx.cfg.agentsProfiles) fx.cfg.profiles = fx.cfg.agentsProfiles;
    return reading(fx.cfg.agentsResult ?? { profiles: [] });
  };
  bridge.agentsSetup = (projectId) => probed("agents_setup", { project_id: projectId });
  bridge.profilesCheck = (ids) => probed("profiles_check", { profile_ids: ids });
  bridge.workspaceOperationGet = (operationId) => {
    log("workspace_operation_get", { operation_id: operationId });
    return fx.cfg.operation ? reading(fx.cfg.operation) : fail({ code: "not_found" });
  };
  bridge.workspaceOperationCancel = (operationId) => {
    log("workspace_operation_cancel", { operation_id: operationId });
    const op = fx.cfg.operation;
    if (!op || op.state !== "running") return fail({ code: "operation_committed" });
    fx.cfg.operation = { ...op, state: "cancelled", cancellable: false, finished_at: "2026-01-02T03:05:00Z" };
    fx.cfg.status = { ...fx.cfg.status, state: "ready", operation: fx.cfg.operation };
    return reading(fx.cfg.operation);
  };
  bridge.intentCreate = (kind, payload) => {
    if (!mine(kind)) return real.intentCreate(kind, payload);
    log("intent_create", { kind, payload });
    const intent_id = crypto.randomUUID();
    fx.ours.set(intent_id, { kind, payload, sends: 0 });
    // A report intent's summary names the goal, IDs, both profiles and the report path (contract 4.4).
    const summary =
      kind === "submit_report"
        ? { project_id: payload.project_id, goal: payload.goal, source_ids: payload.source_ids, writer: payload.workflow.writer.profile_id, reviewer: payload.workflow.reviewer.profile_id, report_path: payload.workflow.report.path }
        : {};
    return Promise.resolve({ intent_id, kind, state: "ready", summary });
  };
  bridge.intentDiscard = (intentId) => {
    if (!fx.ours.has(intentId)) return real.intentDiscard(intentId);
    log("intent_discard", { intent_id: intentId });
    fx.ours.delete(intentId);
    return Promise.resolve(null);
  };
  bridge.intentSend = (intentId) => {
    const intent = fx.ours.get(intentId);
    if (!intent) return real.intentSend(intentId);
    log("intent_send", { intent_id: intentId });
    intent.sends += 1;
    const queue = fx.cfg.send[intent.kind] ?? [];
    const outcome = queue.length > 1 ? queue.shift() : queue[0];
    if (!outcome) return fail({ code: "internal_error" });
    if (outcome.state === "settled") {
      if (outcome.status) fx.cfg.status = { ...fx.cfg.status, ...outcome.status };
      if (outcome.operation) fx.cfg.operation = outcome.operation;
      return Promise.resolve({ g: 1, intent_id: intentId, state: "settled", data: clone(outcome.data) });
    }
    return Promise.resolve({ g: 1, intent_id: intentId, state: outcome.state, error: { code: "internal_error", message: "", details: {}, disposition: "rejected", ...outcome.error } });
  };
  return "installed";
});
