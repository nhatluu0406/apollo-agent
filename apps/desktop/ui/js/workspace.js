// Workspace state and flows (documents contract sections 3, 4 and 8.2).
//
// The service owns every decision: the renderer holds the typed status, one flow at a time and the
// operation it follows. It never builds a path. A native dialog returns a `pick_id` bound to its
// purpose, and the bridge puts the path into the request.

import { bridge, BridgeError } from "./bridge.js";
import { announce } from "./dom.js";
import { t } from "./i18n.js";
import { focusAfterRender, rerender } from "./render.js";
import { attached, onProfileChange, store } from "./state.js";

const KEY = "apollo.workspace";

export const workspace = {
  /** `WorkspaceStatus`, or `null` before the first read. */
  status: null,
  /** The last failed read of the status. */
  readError: null,
  /** The flow on screen, or `null`. */
  flow: null,
  /** The running operation that the renderer follows. */
  operation: null,
  /** Whether the owner dismissed the Home action of an existing profile. */
  dismissed: false,
};

/** The runner offers the workspace operations only when it advertises them (contract 8.1). */
export function workspaceSupported() {
  return attached() && store.attach?.features?.workspace === true;
}

function restoreDismissal() {
  try {
    workspace.dismissed = JSON.parse(localStorage.getItem(KEY) ?? "null")?.dismissed === true;
  } catch {
    workspace.dismissed = false;
  }
}

/** A dismissal is a renderer preference. The service does not store it (contract 3.3). */
export function dismissHomeAction() {
  workspace.dismissed = true;
  try {
    localStorage.setItem(KEY, JSON.stringify({ v: 1, dismissed: true }));
  } catch {
    // The choice then lasts until the window closes.
  }
  rerender();
}

export function status() {
  return workspace.status;
}

/** `first_use`: Home waits for the one confirmation. */
export function needsFirstUse() {
  return workspaceSupported() && workspace.status?.setup === "first_use" && workspace.status.state === "unselected";
}

/** An existing profile that has not chosen yet: Home offers the action and the first use asks. */
export function needsDeferredSetup() {
  return workspaceSupported() && workspace.status?.setup === "existing_profile" && workspace.status.state === "unselected";
}

export function workspaceReady() {
  return workspace.status?.state === "ready";
}

/** The status without its read time, so an unchanged answer is recognized. */
function stable(status) {
  if (!status) return "null";
  const { checked_at: _checkedAt, ...rest } = status;
  return JSON.stringify(rest);
}

/** Read the status again. Each read checks the bound root. An unchanged answer renders nothing,
 * so a read on window focus never replaces the control that the focusing click aimed at. */
let reading = 0;
export async function readWorkspace() {
  if (!workspaceSupported()) {
    workspace.status = null;
    workspace.readError = null;
    return;
  }
  const mine = (reading += 1);
  const before = stable(workspace.status);
  const hadError = workspace.readError !== null;
  try {
    const answer = await bridge.workspaceGet();
    if (mine !== reading) return;
    workspace.status = answer.data;
    workspace.readError = null;
    followOperation(answer.data.operation);
    if (!hadError && before === stable(answer.data)) return;
  } catch (error) {
    if (mine !== reading) return;
    workspace.readError = error instanceof BridgeError ? error : new BridgeError(null);
  }
  rerender();
}

onProfileChange(() => {
  reading += 1;
  workspace.status = null;
  workspace.readError = null;
  workspace.flow = null;
  workspace.operation = null;
});

/** Begin a flow. `target` is `{kind: "portable_default"}` or `{kind: "external", pick}`. */
export function beginFlow(kind, opener = null) {
  workspace.flow = { kind, step: "choose", target: null, candidate: null, plan: null, backup: null, error: null, unknown: null, busy: false, opener, found: null };
  rerender();
}

export function endFlow() {
  const opener = workspace.flow?.opener;
  workspace.flow = null;
  rerender();
  return opener;
}

function failFlow(flow, error) {
  flow.error = error instanceof BridgeError ? error : new BridgeError(error);
  flow.busy = false;
  rerender();
}

/** Use the portable default as the target and check it. */
export async function chooseDefault() {
  const flow = workspace.flow;
  if (!flow || flow.busy) return;
  flow.target = { kind: "portable_default" };
  await check(flow);
}

/** Choose a folder with the native dialog. A cancelled dialog sends nothing and changes nothing. */
export async function chooseFolder(purpose = "workspace") {
  const flow = workspace.flow;
  if (!flow || flow.busy) return false;
  flow.error = null;
  flow.busy = true;
  rerender();
  let pick;
  try {
    pick = await bridge.pickFolder(purpose);
  } catch (error) {
    failFlow(flow, error);
    return false;
  }
  flow.busy = false;
  if (!pick) {
    // Nothing was chosen: the confirmation stays and focus returns to the button.
    rerender();
    return false;
  }
  flow.pick = pick;
  if (flow.kind === "backup") {
    await planBackup(flow, pick);
    return true;
  }
  if (flow.kind === "restore" && flow.step === "choose") {
    flow.backup = pick;
    flow.step = "target";
    rerender();
    return true;
  }
  if (flow.kind === "locate") {
    flow.target = { kind: "external", pick };
    flow.step = "review";
    rerender();
    return true;
  }
  flow.target = { kind: "external", pick };
  await check(flow);
  return true;
}

async function check(flow) {
  flow.busy = true;
  flow.error = null;
  flow.candidate = null;
  flow.step = "checking";
  rerender();
  try {
    const target = flow.target.kind === "portable_default" ? { kind: "portable_default" } : { kind: "external", pick_id: flow.target.pick.pick_id };
    const candidate = (await bridge.workspaceCheck(target)).data;
    if (workspace.flow !== flow) return;
    flow.candidate = candidate;
    flow.step = "review";
    flow.busy = false;
    rerender();
  } catch (error) {
    if (workspace.flow !== flow) return;
    flow.step = "choose";
    failFlow(flow, error);
  }
}

async function planBackup(flow, pick) {
  flow.busy = true;
  flow.step = "planning";
  rerender();
  try {
    flow.plan = (await bridge.workspaceBackupPlan(pick.pick_id)).data;
    flow.reviewed = false;
    flow.step = "review";
    flow.busy = false;
    rerender();
  } catch (error) {
    flow.step = "choose";
    failFlow(flow, error);
  }
}

/** The restore flow picks its backup first and its target second. */
export async function restoreTarget(target) {
  const flow = workspace.flow;
  if (!flow || flow.busy) return;
  flow.target = target;
  flow.step = "review";
  if (target.kind === "portable_default") await check(flow);
  else rerender();
}

export function reviewBackup(reviewed) {
  if (workspace.flow?.kind === "backup") {
    workspace.flow.reviewed = reviewed;
    rerender();
  }
}

/** The request of the confirmation the owner sees. `null` when the flow cannot be confirmed. */
export function confirmation(flow = workspace.flow) {
  if (!flow || flow.busy) return null;
  const rev = workspace.status?.binding_rev ?? 0;
  const target = flow.target && (flow.target.kind === "portable_default" ? { kind: "portable_default" } : { kind: "external", pick_id: flow.target.pick.pick_id });
  switch (flow.kind) {
    case "select": {
      const verdict = flow.candidate?.verdict;
      if (!target || (verdict !== "create" && verdict !== "reuse")) return null;
      return { kind: "workspace_select", payload: { target, mode: verdict, expected_binding_rev: rev } };
    }
    case "locate":
      return target && flow.target.kind === "external" ? { kind: "workspace_locate", payload: { pick_id: flow.target.pick.pick_id, expected_binding_rev: rev } } : null;
    case "relocate":
      return target && flow.candidate?.verdict === "create" ? { kind: "workspace_relocate", payload: { target, expected_binding_rev: rev } } : null;
    case "restore": {
      if (!target || !flow.backup) return null;
      if (flow.target.kind === "portable_default" && flow.candidate?.verdict !== "create") return null;
      return { kind: "workspace_restore", payload: { backup_pick_id: flow.backup.pick_id, target, expected_binding_rev: rev } };
    }
    case "backup":
      if (!flow.plan || (flow.plan.requires_review && !flow.reviewed)) return null;
      return { kind: "workspace_backup", payload: flow.plan.requires_review ? { plan_id: flow.plan.plan_id, reviewed_bytes: flow.plan.bytes } : { plan_id: flow.plan.plan_id } };
    default:
      return null;
  }
}

/** Create the intent and send it once. A rejected answer keeps the confirmation on screen. */
export async function confirm() {
  const flow = workspace.flow;
  const request = confirmation(flow);
  if (!request) return;
  flow.busy = true;
  flow.error = null;
  flow.unknown = null;
  rerender();
  let intent;
  try {
    intent = await bridge.intentCreate(request.kind, request.payload);
  } catch (error) {
    failFlow(flow, error);
    return;
  }
  flow.intent = intent.intent_id;
  await send(flow);
}

/** The explicit replay of an uncertain intent: the same key and payload. */
export async function sendAgain() {
  const flow = workspace.flow;
  if (!flow?.intent || flow.busy) return;
  flow.busy = true;
  flow.unknown = null;
  rerender();
  await send(flow);
}

export async function discardUnknown() {
  const flow = workspace.flow;
  if (!flow?.intent) return;
  await bridge.intentDiscard(flow.intent).catch(() => {});
  flow.intent = null;
  flow.unknown = null;
  rerender();
}

async function send(flow) {
  let result;
  try {
    result = await bridge.intentSend(flow.intent);
  } catch (error) {
    flow.intent = null;
    failFlow(flow, error);
    return;
  }
  if (workspace.flow !== flow) return;
  if (result.state === "settled") {
    await bridge.intentDiscard(flow.intent).catch(() => {});
    flow.intent = null;
    flow.busy = false;
    await settled(flow, result.data);
  } else if (result.state === "rejected") {
    flow.intent = null;
    failFlow(flow, new BridgeError(result.error));
    // A stale binding or a changed workspace needs a fresh status before the owner decides again.
    if (["binding_conflict", "workspace_already_selected", "workspace_busy"].includes(result.error?.code)) readWorkspace();
  } else {
    flow.busy = false;
    flow.unknown = new BridgeError(result.error);
    rerender();
  }
}

async function settled(flow, data) {
  if (flow.kind === "select" || flow.kind === "locate") {
    // The status card shows the new location. The announcement tells assistive technology.
    // After the first-use confirmation its button is gone, so focus starts at Home's title.
    const firstUse = needsFirstUse();
    workspace.flow = null;
    if (firstUse) focusAfterRender("page-title");
    await readWorkspace();
    announce(t("workspace.done.announce"));
    return;
  }
  // Relocate, restore and backup are operations that the service runs in the background.
  flow.step = "operation";
  flow.result = data;
  followOperation(data);
  await readWorkspace();
}

let followed = null;
let timer = null;

/** Follow one running operation by reading it again until it ends. */
export function followOperation(operation) {
  // What the renderer follows stays until the owner dismisses it, though a later read omits it.
  if (!operation && workspace.operation) return;
  workspace.operation = operation ?? null;
  clearTimeout(timer);
  timer = null;
  followed = operation?.state === "running" ? operation.operation_id : null;
  if (followed) timer = setTimeout(pollOperation, 1000);
}

async function pollOperation() {
  const id = followed;
  if (!id) return;
  try {
    const operation = (await bridge.workspaceOperationGet(id)).data;
    if (followed !== id) return;
    workspace.operation = operation;
    if (operation.state === "running") timer = setTimeout(pollOperation, 1000);
    else {
      followed = null;
      await readWorkspace();
    }
  } catch {
    // The runner may be away. The status read after reconnect shows the operation.
    if (followed === id) timer = setTimeout(pollOperation, 3000);
  }
  rerender();
}

export async function cancelOperation() {
  const id = workspace.operation?.operation_id;
  if (!id) return;
  try {
    workspace.operation = (await bridge.workspaceOperationCancel(id)).data;
  } catch (error) {
    if (workspace.flow) workspace.flow.error = error;
  }
  await readWorkspace();
}

/** Forget a finished operation after the owner has seen it. */
export function acknowledgeOperation() {
  if (workspace.operation && workspace.operation.state !== "running") workspace.operation = null;
  rerender();
}

restoreDismissal();
