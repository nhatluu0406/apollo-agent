// Profile backup flow (profile-backup contract section 8).
//
// The service owns every decision. The renderer holds one flow: a destination pick, the plan the
// service measured, the owner's review, one intent and the operation it follows. It never builds a
// path. Restore is offline in the CLI, so the renderer only explains it.

import { bridge, BridgeError } from "./bridge.js";
import { announce } from "./dom.js";
import { t } from "./i18n.js";
import { rerender } from "./render.js";
import { attached, onProfileChange, store } from "./state.js";

export const profileBackup = {
  /** The flow on screen, or `null`. */
  flow: null,
};

export function profileBackupSupported() {
  return attached() && store.attach?.features?.profile_backup === true;
}

onProfileChange(() => {
  stopFollowing();
  profileBackup.flow = null;
});

export function beginBackup(opener = null) {
  stopFollowing();
  profileBackup.flow = { step: "choose", pick: null, plan: null, include: false, reviewed: false, error: null, unknown: null, intent: null, busy: false, operation: null, opener };
  rerender();
}

export function endBackup() {
  stopFollowing();
  const opener = profileBackup.flow?.opener ?? null;
  profileBackup.flow = null;
  rerender();
  return opener;
}

function fail(flow, error) {
  flow.error = error instanceof BridgeError ? error : new BridgeError(error);
  flow.busy = false;
  rerender();
}

/** Choose the destination with the native dialog. A cancelled dialog changes nothing. */
export async function chooseDestination() {
  const flow = profileBackup.flow;
  if (!flow || flow.busy) return false;
  flow.error = null;
  flow.busy = true;
  rerender();
  let pick;
  try {
    pick = await bridge.pickFolder("backup_destination");
  } catch (error) {
    fail(flow, error);
    return false;
  }
  flow.busy = false;
  if (!pick) {
    rerender();
    return false;
  }
  flow.pick = pick;
  await plan(flow);
  return true;
}

async function plan(flow) {
  flow.busy = true;
  flow.error = null;
  flow.step = "planning";
  rerender();
  try {
    const answer = (await bridge.profileBackupPlan(flow.pick.pick_id, flow.include)).data;
    if (profileBackup.flow !== flow) return;
    flow.plan = answer;
    flow.reviewed = false;
    flow.step = "review";
    flow.busy = false;
    rerender();
  } catch (error) {
    if (profileBackup.flow !== flow) return;
    flow.step = flow.plan ? "review" : "choose";
    fail(flow, error);
  }
}

/** Include or leave out an external workspace. The service measures again. */
export async function includeWorkspace(include) {
  const flow = profileBackup.flow;
  if (!flow?.pick || flow.busy || flow.include === include) return;
  flow.include = include;
  await plan(flow);
}

export function reviewSize(reviewed) {
  const flow = profileBackup.flow;
  if (!flow) return;
  flow.reviewed = reviewed;
  rerender();
}

/** The request the owner confirms, or `null` while it cannot be confirmed. */
export function backupRequest(flow = profileBackup.flow) {
  if (!flow?.plan || flow.busy || flow.step !== "review") return null;
  if (flow.plan.requires_review && !flow.reviewed) return null;
  return { kind: "profile_backup", payload: flow.plan.requires_review ? { plan_id: flow.plan.plan_id, reviewed_bytes: flow.plan.bytes } : { plan_id: flow.plan.plan_id } };
}

/** Create the intent and send it once. A refusal keeps the review on screen with its reason. */
export async function startBackup() {
  const flow = profileBackup.flow;
  const request = backupRequest(flow);
  if (!request) return;
  flow.busy = true;
  flow.error = null;
  flow.unknown = null;
  rerender();
  try {
    flow.intent = (await bridge.intentCreate(request.kind, request.payload)).intent_id;
  } catch (error) {
    fail(flow, error);
    return;
  }
  await send(flow);
}

/** Try again after `backup_busy`: the same plan, a new request. A stale plan is measured again. */
export async function retryBackup() {
  const flow = profileBackup.flow;
  if (!flow || flow.busy) return;
  if (flow.error?.code === "backup_plan_stale" || flow.error?.code === "not_found") {
    await plan(flow);
    return;
  }
  await startBackup();
}

export async function sendBackupAgain() {
  const flow = profileBackup.flow;
  if (!flow?.intent || flow.busy) return;
  flow.busy = true;
  flow.unknown = null;
  rerender();
  await send(flow);
}

export async function discardBackupIntent() {
  const flow = profileBackup.flow;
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
    fail(flow, error);
    return;
  }
  if (profileBackup.flow !== flow) return;
  if (result.state === "settled") {
    await bridge.intentDiscard(flow.intent).catch(() => {});
    flow.intent = null;
    flow.busy = false;
    flow.step = "operation";
    follow(flow, result.data);
  } else if (result.state === "rejected") {
    flow.intent = null;
    fail(flow, new BridgeError(result.error));
  } else {
    flow.busy = false;
    flow.unknown = new BridgeError(result.error);
    rerender();
  }
}

let timer = null;

function stopFollowing() {
  clearTimeout(timer);
  timer = null;
}

function follow(flow, operation) {
  stopFollowing();
  flow.operation = operation;
  if (operation?.state === "running") timer = setTimeout(() => poll(flow), 1000);
  else if (operation?.state === "committed") announce(t("pbackup.done.announce"));
  rerender();
}

async function poll(flow) {
  const id = flow.operation?.operation_id;
  if (!id || profileBackup.flow !== flow) return;
  try {
    const operation = (await bridge.profileBackupGet(id)).data;
    if (profileBackup.flow !== flow) return;
    follow(flow, operation);
  } catch (error) {
    if (profileBackup.flow !== flow) return;
    // The operation lives in the runner. After a runner restart it is gone (contract 3.2).
    if (error?.code === "not_found") {
      flow.operation = { ...flow.operation, state: "failed", error: { code: "interrupted" } };
      rerender();
      return;
    }
    timer = setTimeout(() => poll(flow), 3000);
  }
}
