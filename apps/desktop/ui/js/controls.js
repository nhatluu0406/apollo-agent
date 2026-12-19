// Stop and explicit Retry of one exact attempt (screen contract 4.3, bridge contract 4.4).
//
// Stop takes no key and is idempotent by target, so the owner repeats it after an uncertain result.
// Retry is a bridge intent: the bridge owns the key, and only the owner's Retry or Send again sends
// it. Nothing here runs on reconnect or on a timer, apart from watching a send already in flight.

import { bridge, BridgeError } from "./bridge.js";
import { confirmDialog } from "./dialog.js";
import { announce, h, icon } from "./dom.js";
import { t } from "./i18n.js";
import { focusAfterRender, rerender } from "./render.js";
import { latestAttempt, refreshRun, RETRYABLE, terminal } from "./run.js";
import { attached, load, loadIntents, store } from "./state.js";
import { submitUi } from "./submit.js";
import { errorNotice } from "./views/common.js";

/** Per run: a Stop in flight and the last Stop failure. */
const stops = new Map();
/** Per run: a Retry being decided or sent, and the last refusal. */
const retries = new Map();
/** Receipts this page already took, so one that stays listed is not handled twice. */
const taken = new Set();
/** Bumped when the profile changes, so nothing of the old one goes on. */
let epoch = 0;

export function forgetControls() {
  epoch += 1;
  stops.clear();
  retries.clear();
}

function entry(map, runId) {
  if (!map.has(runId)) map.set(runId, { busy: false, sending: false, error: null });
  return map.get(runId);
}

/** Whether focus is still where the control left it, so moving it takes nothing from the owner. */
function focusStayed(...keys) {
  const at = document.activeElement?.dataset?.k;
  return at === undefined || keys.includes(at);
}

function stoppable(run) {
  return !terminal(run) && !run.cancel_requested;
}

/** Whether the owner can stop this attempt now: the runner can take it and no Stop is in flight. */
export function stopOffered(run) {
  return stoppable(run) && !stops.get(run.run_id)?.busy && attached();
}

/** `done` is where focus goes once the runner has the request. */
export async function stop(runId, key, done) {
  const own = entry(stops, runId);
  if (own.busy || !attached()) return;
  const of = epoch;
  const from = location.hash;
  own.busy = true;
  own.error = null;
  rerender();
  try {
    await bridge.runStop(runId);
  } catch (error) {
    // `already_terminal`: the read below shows how it ended.
    if (error.code !== "already_terminal") own.error = error instanceof BridgeError ? error : new BridgeError(null);
  }
  own.busy = false;
  if (of !== epoch) return;
  if (own.error) announce(t(own.error.disposition === "unknown" ? "stop.unknown" : "error.code", { code: own.error.code }));
  else announce(t("stop.requested"));
  if (location.hash === from && focusStayed(key)) focusAfterRender(own.error ? key : done);
  await refreshRun();
  rerender();
}

export function stopButton(run, { key = "stop", done = "state-chip", small = false } = {}) {
  if (!stoppable(run)) return null;
  return h(
    "button",
    { class: small ? "btn sm danger" : "btn danger", type: "button", "data-k": key, "data-stop": run.run_id, disabled: !stopOffered(run), onclick: () => stop(run.run_id, key, done) },
    icon("stop", "s"),
    t("stop.action"),
  );
}

export function stopNotice(run) {
  const error = stops.get(run.run_id)?.error;
  // A recorded Stop or a settled attempt is the answer to an uncertain one.
  if (!error || !stoppable(run)) return null;
  if (error.disposition !== "unknown") return errorNotice(error, { k: "stop-error" });
  return h(
    "div",
    { class: "notice warn", "data-k": "stop-error", "data-stop-error": error.code },
    icon("alert", "s"),
    h("div", { class: "grow" }, h("span", {}, t("stop.unknown")), h("span", { class: "xs faint" }, t("error.code", { code: error.code }))),
  );
}

/** The retry that has no definite result yet: `ready`, `sending` or `unknown`. */
function openRetry(runId) {
  return store.retryIntents?.find((intent) => intent.summary.run_id === runId && intent.state !== "settled") ?? null;
}

/** Why the attempt on screen cannot be retried, or `null`. `latest` is the newest attempt, if read. */
function blocked(run, latest) {
  if (latest && latest.run_id !== run.run_id) return "stale_attempt";
  if (run.reconciliation_required) return "reconciliation_required";
  // The goal is present only while the project and every note of the attempt are still granted.
  if (run.goal === undefined || run.goal === null) return "grant_revoked";
  return null;
}

/** Whether the owner can retry this attempt now, as the Retry control of its view would. */
export function retryOffered(run, latest) {
  const own = retries.get(run.run_id);
  return Boolean(RETRYABLE.includes(run.state) && latest && !blocked(run, latest) && !openRetry(run.run_id) && store.retryIntents !== null && !own?.busy && !own?.sending && attached());
}

/** Open the attempt that the runner admitted, once, and drop the receipt. */
async function consume(intentId, previous, admission) {
  taken.add(intentId);
  submitUi.replayed = admission.replayed ? admission.run_id : null;
  // An owner who has left the retried attempt stays where they are.
  if (location.hash === `#/chat/${previous}`) location.hash = `#/chat/${admission.run_id}`;
  await bridge.intentDiscard(intentId).catch(() => {});
  await loadIntents();
}

async function refuse(runId, error) {
  const own = entry(retries, runId);
  own.error = error instanceof BridgeError ? error : new BridgeError(null);
  announce(t("error.code", { code: own.error.code }));
  // The composer must stop offering a note that lost its grant.
  if (own.error.code === "grant_revoked") await load();
  // Read the attempts again, so the refusal can link to the right one.
  await refreshRun();
  if (location.hash === `#/chat/${runId}`) focusAfterRender("retry-notice");
}

/** Send one retry intent: the first send, or the owner's repeat with the same key. */
async function send(intentId, runId) {
  const own = entry(retries, runId);
  own.sending = true;
  own.error = null;
  rerender();
  try {
    let result;
    try {
      result = await bridge.intentSend(intentId);
    } catch (error) {
      // `intent_unknown`: the bridge no longer holds it, so nothing can be resent.
      await loadIntents();
      return await refuse(runId, error);
    }
    if (result.state === "settled") return await consume(intentId, runId, result.data);
    await loadIntents();
    if (result.state === "rejected") return await refuse(runId, new BridgeError(result.error));
    announce(t("retry.unknown"));
    if (location.hash === `#/chat/${runId}`) focusAfterRender("retry-again");
  } finally {
    own.sending = false;
    rerender();
  }
}

/**
 * The owner's Retry: check the current authority, state the effect, then send one intent for the
 * exact attempt on screen.
 */
export async function retry(runId) {
  const own = entry(retries, runId);
  if (own.busy || own.sending || !attached() || openRetry(runId)) return;
  own.busy = true;
  own.error = null;
  const of = epoch;
  // The dialog can outlive the view: confirm only for the attempt it was opened on.
  const here = () => of === epoch && attached() && location.hash === `#/chat/${runId}`;
  try {
    let current;
    let latest;
    try {
      current = (await bridge.runSummaryGet(runId)).data;
      latest = await latestAttempt(current.task_id);
    } catch (error) {
      if (here()) await refuse(runId, error);
      return;
    }
    if (!here()) return;
    if (!RETRYABLE.includes(current.state) || !latest || blocked(current, latest)) {
      // The view shows why.
      await refreshRun();
      return;
    }
    const choice = await confirmDialog({
      title: t("retry.title"),
      body: t("retry.effect", { next: current.attempt_number + 1, n: current.attempt_number }),
      actions: [
        { id: "cancel", label: t("action.cancel"), autofocus: true },
        { id: "retry", label: t("retry.confirm", { next: current.attempt_number + 1 }), kind: "primary" },
      ],
      restore: () => document.querySelector('[data-k="retry"]'),
    });
    if (choice !== "retry" || !here()) return;
    let intent;
    try {
      intent = await bridge.intentCreate("retry", { run_id: runId });
    } catch (error) {
      await refuse(runId, error);
      return;
    }
    await send(intent.intent_id, runId);
  } finally {
    own.busy = false;
    rerender();
  }
}

async function sendAgain(intent) {
  const runId = intent.summary.run_id;
  const own = entry(retries, runId);
  if (own.busy || own.sending || !attached()) return;
  await send(intent.intent_id, runId);
}

async function discard(intent) {
  const choice = await confirmDialog({
    title: t("intent.discard.title"),
    body: t("retry.discard.body"),
    actions: [
      { id: "discard", label: t("intent.discard"), kind: "danger" },
      { id: "keep", label: t("intent.keep"), kind: "primary", autofocus: true },
    ],
    restore: () => document.querySelector('[data-k="retry-discard"]'),
  });
  if (choice !== "discard") return;
  await bridge.intentDiscard(intent.intent_id).catch(() => {});
  await loadIntents();
  focusAfterRender("retry");
  rerender();
}

function intentNotice(intent, sending) {
  if (sending || intent.state === "sending") {
    return h("p", { class: "status-line", "data-retry-intent": "sending" }, h("span", { class: "spin", "aria-hidden": "true" }), t("composer.sending"));
  }
  const unknown = intent.state === "unknown";
  return h(
    "div",
    { class: "notice warn", "data-retry-intent": intent.state },
    icon("alert", "s"),
    h(
      "div",
      { class: "grow" },
      h("b", {}, t(unknown ? "retry.unknown" : "retry.ready")),
      unknown ? h("span", {}, t("retry.unknown.body")) : null,
      h(
        "div",
        { class: "actions" },
        h("button", { class: "btn sm primary", type: "button", "data-k": "retry-again", disabled: !attached(), onclick: () => sendAgain(intent) }, t(unknown ? "intent.send_again" : "intent.send")),
        h("button", { class: "btn sm", type: "button", "data-k": "retry-discard", onclick: () => discard(intent) }, t("intent.discard")),
      ),
    ),
  );
}

const REFUSALS = ["stale_attempt", "run_already_active", "reconciliation_required", "grant_revoked", "already_terminal"];

/** The retry part of a settled attempt: the control, why it is not there, or a send without result. */
export function retrySection(run, latest) {
  if (!terminal(run)) return null;
  const intent = openRetry(run.run_id);
  const own = retries.get(run.run_id);
  const retryable = RETRYABLE.includes(run.state);
  const why = retryable ? blocked(run, latest) : null;
  // What the attempt shows now outlives an older refusal with the same code.
  const refused = own?.error && own.error.code !== why ? own.error : null;
  if (!retryable && !refused && !intent) return null;
  const newer = latest && latest.run_id !== run.run_id ? latest : null;
  const link = newer
    ? h("a", { class: "btn sm", href: `#/chat/${newer.run_id}`, "data-k": "retry-latest" }, t("retry.open", { n: newer.attempt_number }))
    : null;
  const explain = (code, k, extra) =>
    h(
      "div",
      { class: "notice warn", tabindex: "-1", "data-k": k, ...extra },
      icon("alert", "s"),
      h(
        "div",
        { class: "grow" },
        h("span", {}, t(`retry.error.${code}`)),
        h("span", { class: "xs faint" }, t("error.code", { code })),
        link ? h("div", { class: "actions" }, link) : null,
      ),
    );
  let notice = null;
  if (refused) {
    notice = REFUSALS.includes(refused.code)
      ? explain(refused.code, "retry-notice", { "data-retry-error": refused.code })
      : h("div", { tabindex: "-1", "data-k": "retry-notice" }, errorNotice(refused));
  }
  let control = null;
  if (intent) control = intentNotice(intent, own?.sending);
  else if (why) {
    // The refusal that the attempt now shows by itself is one notice, which takes the focus.
    const answered = own?.error?.code === why;
    // One link is enough when a refusal above already offers it.
    control = refused && REFUSALS.includes(refused.code) ? null : explain(why, answered ? "retry-notice" : "retry-blocked", { "data-retry-blocked": why, "data-retry-error": answered ? why : false });
  } else if (retryable) {
    control = h(
      "div",
      { class: "actions" },
      h(
        "button",
        { class: "btn primary", type: "button", "data-k": "retry", disabled: !latest || own?.sending || store.retryIntents === null || !attached(), onclick: () => retry(run.run_id) },
        icon("refresh", "s"),
        t("retry.action"),
      ),
    );
  }
  return h("div", { class: "stack-cards", "data-section": "retry" }, notice, control);
}

let watching = false;

/**
 * Follow up on a retry that this page did not send, after a reload: a settled receipt opens its
 * attempt from the retried one. A send in flight is only observed, never repeated.
 */
export async function reconcileRetry() {
  if (watching || [...retries.values()].some((own) => own.sending)) return;
  const on = (id) => location.hash === `#/chat/${id}`;
  const settled = store.retryIntents?.find(
    (intent) => intent.state === "settled" && !taken.has(intent.intent_id) && (on(intent.summary.run_id) || on(intent.result.data.run_id)),
  );
  const sending = store.retryIntents?.some((intent) => intent.state === "sending" && on(intent.summary.run_id));
  if (!settled && !sending) return;
  watching = true;
  try {
    if (settled) {
      await consume(settled.intent_id, settled.summary.run_id, settled.result.data);
    } else {
      await new Promise((resolve) => setTimeout(resolve, 500));
      await loadIntents();
    }
  } finally {
    watching = false;
  }
  rerender();
}
