// The goal draft and the submit intent (bridge contract 4.4, screen contract 4.2).
//
// The draft survives reload in session storage. The idempotency key and payload stay in the bridge.
// `intent_send` runs only for the owner's Send or Send again, never on reload, reconnect or timer:
// an uncertain result stays visible until the owner decides.

import { bridge, BridgeError } from "./bridge.js";
import { confirmDialog } from "./dialog.js";
import { REPORT_ERRORS } from "./copy/report.js";
import { announce } from "./dom.js";
import { t } from "./i18n.js";
import { focusAfterRender, rerender } from "./render.js";
import { defaultRoles, effectiveReportPath, ineligible, loadProfiles, profileById, REPORT_MAX_SOURCES, reportAvailable, reportPathError, reportSelection, reportUi, shownProfiles } from "./report-request.js";
import { attached, load, loadIntents, sourcesOf, store } from "./state.js";
import { errorText } from "./views/common.js";

const DRAFT_KEY = "apollo.draft";
const PROJECT_KEY = "apollo.lastProject";
export const MAX_SOURCES = 2;
/** How often to look again at a send that an earlier page started. */
const SENDING_POLL_MS = 500;

/**
 * `error` is the last definite refusal and `sent` the summary of the request it answers. `replayed`
 * is the run that an earlier send had admitted.
 */
export const submitUi = { busy: false, error: null, sent: null, replayed: null };

/** Refusals that another Writer or Reviewer, or a new check of the chosen one, resolves. */
const PROFILE_ERRORS = ["profile_unavailable", "profile_not_found", "profile_disabled", "profile_revision_mismatch", "readiness_unknown", "readiness_stale", "not_signed_in"];

let draft = null;
/** Receipts this page already took, so one that stays listed is not handled in a loop. */
const taken = new Set();

function read(storage, key) {
  try {
    return storage.getItem(key);
  } catch {
    return null;
  }
}

function write(storage, key, value) {
  try {
    storage.setItem(key, value);
  } catch {
    // The value then lasts until the page reloads.
  }
}

/** A stored `shown` selection, or nothing. */
function selection(value) {
  return value && typeof value.projectId === "string" && Array.isArray(value.sourceIds) ? value : null;
}

/** The draft of the attached profile. Another profile starts empty. */
export function currentDraft() {
  const profile = store.attach?.profile_id ?? null;
  if (draft && (profile === null || draft.profile === profile)) return draft;
  let stored = null;
  try {
    stored = JSON.parse(read(sessionStorage, DRAFT_KEY) ?? "null");
  } catch {
    // Unreadable: start empty.
  }
  const usable = stored && stored.v === 1 && stored.profile === profile && typeof stored.goal === "string";
  const text = (value) => (typeof value === "string" ? value : null);
  draft = usable
    ? {
        v: 1,
        profile,
        goal: stored.goal,
        projectId: stored.projectId ?? null,
        sourceIds: Array.isArray(stored.sourceIds) ? stored.sourceIds : null,
        shown: selection(stored.shown),
        workflow: stored.workflow === "reviewed_report" || stored.workflow === "comparison" ? stored.workflow : null,
        writer: text(stored.writer),
        reviewer: text(stored.reviewer),
        reportPath: text(stored.reportPath) ?? "",
      }
    : { v: 1, profile, goal: "", projectId: null, sourceIds: null, shown: null, workflow: null, writer: null, reviewer: null, reportPath: "" };
  return draft;
}

function saveDraft() {
  write(sessionStorage, DRAFT_KEY, JSON.stringify(currentDraft()));
}

export function setGoal(goal) {
  currentDraft().goal = goal;
  saveDraft();
}

/**
 * Whether the draft asks for a reviewed report. A plain request is a reviewed report wherever the
 * runner offers one (PLAN WF1.2b); a comparison runs only when the owner chose Compare notes, or on
 * a runner without reports, where the composer says so and shows the direction.
 */
export function wantsReport() {
  const { workflow } = currentDraft();
  return workflow === "reviewed_report" || (workflow === null && reportAvailable());
}

/** Fill an empty Writer or Reviewer when the eligible profiles leave only one sensible choice. */
export function fillRoles() {
  const current = currentDraft();
  if (current.writer && current.reviewer) return;
  const roles = defaultRoles(shownProfiles() ?? [], current.writer, current.reviewer);
  if (!roles) return;
  if (!current.writer) current.writer = roles.writer;
  if (!current.reviewer && roles.reviewer !== current.writer) current.reviewer = roles.reviewer;
  saveDraft();
}

/** Swap the two notes of a comparison, so the earlier revision is Before and the later one After. */
export function swapSources(projectId) {
  const chosen = selectedSources(projectId);
  if (chosen.length !== 2) return;
  Object.assign(currentDraft(), { projectId, sourceIds: [chosen[1], chosen[0]] });
  submitUi.error = null;
  saveDraft();
}

export function setWorkflow(workflow) {
  currentDraft().workflow = workflow === "reviewed_report" ? "reviewed_report" : "comparison";
  submitUi.error = null;
  saveDraft();
}

/** `role` is `writer` or `reviewer`. A Reviewer equal to the new Writer is cleared. */
export function setRole(role, profileId) {
  const current = currentDraft();
  current[role] = profileId || null;
  if (role === "writer" && current.reviewer === current.writer) current.reviewer = null;
  submitUi.error = null;
  saveDraft();
}

export function setReportPath(path) {
  // A refused name is answered by the edit. Any other refusal stays until its own cause changes.
  if (refusalSpot() === "report-path") submitUi.error = null;
  currentDraft().reportPath = path;
  saveDraft();
}

/** How many notes one send may name. */
export function maxSources() {
  return wantsReport() ? REPORT_MAX_SOURCES : MAX_SOURCES;
}

/** The chosen project: the draft's, else the last used, else the first with notes. */
export function selectedProject() {
  const projects = store.projects ?? [];
  const find = (id) => projects.find((project) => project.project_id === id);
  return (
    find(currentDraft().projectId) ??
    find(currentDraft().shown?.projectId) ??
    find(read(localStorage, PROJECT_KEY)) ??
    projects.find((project) => sourcesOf(project.project_id).length > 0) ??
    projects[0] ??
    null
  );
}

export function chooseProject(projectId) {
  Object.assign(currentDraft(), { projectId, sourceIds: null, shown: null });
  submitUi.error = null;
  saveDraft();
}

/** Active notes of the project in the runner's list order, which `apollo source list` shows too. */
export function availableSources(projectId) {
  return sourcesOf(projectId).filter((source) => source.grant_active);
}

const availableIds = (projectId) => availableSources(projectId).map((source) => source.source_id);

/** The selection the owner stands by: the one they made, else the default they were shown. */
function heldSelection() {
  const { projectId, sourceIds, shown } = currentDraft();
  return sourceIds && projectId ? { projectId, sourceIds } : (shown ?? null);
}

/** Whether a note or the project of that selection has lost its grant. Nothing is sent meanwhile. */
export function selectionLost() {
  const held = heldSelection();
  if (!held || !store.projects) return false;
  const available = availableIds(held.projectId);
  return !store.projects.some((project) => project.project_id === held.projectId) || held.sourceIds.some((id) => !available.includes(id));
}

/**
 * The notes to send, in send order. The first two are chosen until the owner changes them. A lost
 * note is never replaced by another one.
 */
export function selectedSources(projectId) {
  const available = availableIds(projectId);
  const held = heldSelection();
  if (held?.projectId === projectId && (currentDraft().sourceIds || selectionLost())) {
    return held.sourceIds.filter((id) => available.includes(id)).slice(0, maxSources());
  }
  return available.slice(0, maxSources());
}

/** The picker shows this selection, so a later loss of authority is measured against it. */
export function noteShown(projectId) {
  if (selectionLost()) return;
  const shown = { projectId, sourceIds: selectedSources(projectId) };
  if (JSON.stringify(currentDraft().shown) === JSON.stringify(shown)) return;
  currentDraft().shown = shown;
  saveDraft();
}

export function toggleSource(projectId, sourceId, on) {
  const chosen = selectedSources(projectId).filter((id) => id !== sourceId);
  if (on && chosen.length < maxSources()) chosen.push(sourceId);
  Object.assign(currentDraft(), { projectId, sourceIds: chosen });
  submitUi.error = null;
  saveDraft();
}

/** Before a note is revoked: keep a selection that holds it, chosen or default, as it was shown. */
export function holdSelection(projectId, sourceId) {
  if (selectedProject()?.project_id !== projectId) return;
  const chosen = selectedSources(projectId);
  if (!chosen.includes(sourceId)) return;
  Object.assign(currentDraft(), { projectId, sourceIds: chosen });
  saveDraft();
}

/** The owner accepts the selection without the revoked notes. */
export function keepSelection(projectId) {
  Object.assign(currentDraft(), { projectId, sourceIds: selectedSources(projectId), shown: null });
  submitUi.error = null;
  saveDraft();
}

/** The submit intent that still needs a result or a decision: `ready`, `sending` or `unknown`. */
export function openSubmit() {
  return store.submitIntents?.find((intent) => intent.state !== "settled") ?? null;
}

export function canSend() {
  const project = selectedProject();
  return Boolean(
    attached() &&
      !submitUi.busy &&
      store.submitIntents !== null &&
      !openSubmit() &&
      project &&
      currentDraft().goal !== "" &&
      selectedSources(project.project_id).length > 0 &&
      !selectionLost() &&
      (!wantsReport() || (reportAvailable() && !reportSelection(currentDraft()).error)),
  );
}

function onComposer() {
  return location.hash === "#/home" || location.hash === "#/chat";
}

/**
 * Forget a sent draft, open the exact attempt and drop the receipt. The receipt is the only record
 * of the destination until the route names it, so the route changes before the first wait: a reload
 * at any later point opens the same attempt. An owner who has left the composer stays where they are.
 */
async function accept(intentId, payload, admission) {
  const current = currentDraft();
  if (current.goal === payload.goal) {
    // The workflow and its profiles stay chosen. A report name is used once.
    Object.assign(current, { goal: "", sourceIds: null, shown: null, ...(payload.report_path ? { reportPath: "" } : {}) });
    saveDraft();
  }
  write(localStorage, PROJECT_KEY, payload.project_id);
  submitUi.replayed = admission.replayed ? admission.run_id : null;
  if (onComposer()) location.hash = `#/chat/${admission.run_id}`;
  taken.add(intentId);
  await bridge.intentDiscard(intentId).catch(() => {});
  await loadIntents();
}

async function settle(intentId, payload) {
  let result;
  try {
    result = await bridge.intentSend(intentId);
  } catch (error) {
    // `intent_unknown`: the bridge no longer holds it, so nothing can be resent.
    await loadIntents();
    return refuse(error);
  }
  if (result.state === "settled") return accept(intentId, payload, result.data);
  await loadIntents();
  if (result.state === "rejected") {
    const error = new BridgeError(result.error);
    // The picker must stop offering notes that lost their grant.
    if (error.code === "grant_revoked") await load();
    // A refused report may name a profile that changed: the pickers show it as it is now.
    if (payload.report_path) await loadProfiles(true);
    return refuse(error);
  }
  announce(t("intent.unknown"));
}

function refuse(error) {
  submitUi.error = error instanceof BridgeError ? error : new BridgeError(null);
  announce(refusalText());
}

/** The whole reason of the last refusal in the owner's language, as shown and as announced. */
export function refusalText() {
  const { error, sent } = submitUi;
  if (REPORT_ERRORS.includes(error.code)) return t(`error.${error.code}`);
  if (error.code === "invalid_request" && sent?.report_path) return t(reportPathError(sent.report_path) ? "report.path.invalid" : "report.refused.invalid");
  if (error.code === "grant_revoked" || error.code === "invalid_request" || error.disposition === "unavailable") return errorText(error);
  // Any other code is open vocabulary: a neutral sentence, with the code beside it.
  return t("error.generic");
}

/**
 * The part of the composer that the last refusal belongs to, or `null` without one: `report-path`,
 * `report-writer` or `report-reviewer` for that field, `goal` for a comparison or a lost note, and
 * `send` for the rest. A field counts only while it still holds what was refused.
 */
export function refusalSpot() {
  const { error, sent } = submitUi;
  if (!error) return null;
  if (!sent?.report_path || error.code === "grant_revoked") return "goal";
  const draft = currentDraft();
  if (!wantsReport() || !reportAvailable()) return "send";
  const badName = error.code === "path_occupied" || (error.code === "invalid_request" && reportPathError(sent.report_path));
  if (badName && effectiveReportPath(draft) === sent.report_path) return "report-path";
  if (PROFILE_ERRORS.includes(error.code) && shownProfiles()?.length && draft.writer === sent.writer && draft.reviewer === sent.reviewer) return refusedRole(draft);
  return "send";
}

/** The Reviewer when only the Reviewer cannot take its step any more, else the Writer. */
function refusedRole(draft) {
  const usable = (id, other) => {
    const item = profileById(id);
    return item !== null && ineligible(item, other) === null;
  };
  return usable(draft.writer, null) && !usable(draft.reviewer, draft.writer) ? "report-reviewer" : "report-writer";
}

/** What resolves a refusal shown beside Send: `storage`, `comparison` or nothing but another Send. */
export function refusalAction() {
  const code = submitUi.error?.code;
  if (code === "workspace_unselected" || code === "workspace_unavailable") return "storage";
  return code === "capability_unavailable" && wantsReport() ? "comparison" : null;
}

function refusalFocus() {
  const spot = refusalSpot();
  if (spot !== "send") return spot;
  const action = refusalAction();
  if (action) return `submit-${action}`;
  return canSend() ? "send" : "submit-error";
}

/**
 * Whether an answer may still move focus. The page must be the one that sent, with focus where the
 * send left it: nowhere, because its control was disabled, or in the goal it was sent from.
 */
function focusStayed(from, goal) {
  if (location.hash !== from) return false;
  const active = document.activeElement;
  if (!active || active === document.body) return true;
  return active.dataset.k === "goal" && currentDraft().goal === goal;
}

/** Send `sent`, the summary of the request. Only this page's own answer moves focus. */
async function run(sent, action) {
  const from = location.hash;
  submitUi.busy = true;
  submitUi.error = null;
  submitUi.sent = sent;
  rerender();
  try {
    await action();
  } finally {
    submitUi.busy = false;
    if (focusStayed(from, sent.goal)) {
      if (submitUi.error) focusAfterRender(refusalFocus(), "submit-error");
      else if (openSubmit()?.state === "unknown") focusAfterRender("submit-again");
    }
    rerender();
  }
}

/**
 * A normal Send: one intent, sent once. A reviewed report reads the profile list again first, so a
 * profile that changed or lost its readiness since the composer showed it is refused here, and the
 * bridge refuses the intent when the runner no longer advertises the workflow.
 */
export async function submit() {
  if (!canSend()) return;
  const project = selectedProject();
  const payload = {
    project_id: project.project_id,
    goal: currentDraft().goal,
    source_ids: selectedSources(project.project_id),
  };
  const report = wantsReport();
  const { writer, reviewer } = currentDraft();
  await run(report ? { ...payload, writer, reviewer, report_path: effectiveReportPath(currentDraft()) } : payload, async () => {
    let kind = "submit";
    let body = payload;
    let shown = payload;
    if (report) {
      if (!(await loadProfiles(true))) return refuse(reportUi.error ?? new BridgeError(null));
      const chosen = reportSelection(currentDraft());
      if (chosen.error) return refuse(new BridgeError({ code: chosen.error === "path" ? "invalid_request" : "profile_unavailable", message: "" }));
      kind = "submit_report";
      body = { ...payload, workflow: chosen.workflow };
      // The same fields as the bridge's summary of this intent.
      shown = { ...payload, writer: chosen.workflow.writer.profile_id, reviewer: chosen.workflow.reviewer.profile_id, report_path: chosen.workflow.report.path };
    }
    let intent;
    try {
      intent = await bridge.intentCreate(kind, body);
    } catch (error) {
      return refuse(error);
    }
    await settle(intent.intent_id, shown);
  });
}

/** The owner's explicit repeat: the same intent, so the same key and payload. */
export async function sendAgain(intent) {
  if (submitUi.busy || !attached()) return;
  await run(intent.summary, () => settle(intent.intent_id, intent.summary));
}

export async function discardSubmit(intent) {
  const choice = await confirmDialog({
    title: t("intent.discard.title"),
    body: t("submit.discard.body"),
    actions: [
      { id: "discard", label: t("intent.discard"), kind: "danger" },
      { id: "keep", label: t("intent.keep"), kind: "primary", autofocus: true },
    ],
    restore: () => document.querySelector('[data-k="submit-discard"]'),
  });
  if (choice !== "discard") return;
  await bridge.intentDiscard(intent.intent_id).catch(() => {});
  await loadIntents();
  focusAfterRender("goal");
  rerender();
}

let watching = false;

/**
 * Follow up on a send that this page did not start, after a reload. On the composer a settled
 * receipt opens its attempt, and on that attempt's own route it is only dropped. A send in flight
 * is only observed: calling `intent_send` for it could repeat it.
 */
export async function reconcileSubmit() {
  if (submitUi.busy || watching) return;
  const settled = store.submitIntents?.find(
    (intent) =>
      intent.state === "settled" &&
      !taken.has(intent.intent_id) &&
      (onComposer() || location.hash === `#/chat/${intent.result.data.run_id}`),
  );
  const sending = onComposer() && store.submitIntents?.some((intent) => intent.state === "sending");
  if (!settled && !sending) return;
  watching = true;
  try {
    if (settled) {
      await accept(settled.intent_id, settled.summary, settled.result.data);
    } else {
      await new Promise((resolve) => setTimeout(resolve, SENDING_POLL_MS));
      await loadIntents();
    }
  } finally {
    watching = false;
  }
  rerender();
}
