// Runner lifecycle actions shared by Welcome and Settings, Runner (bridge contract 3.3).
//
// Stop runner names one instance and is sent once. The bridge never resends it, never terminates
// the process and refuses Start until the runner has exited. The renderer only offers what the
// attach state allows and shows the outcome the bridge settled.

import { bridge, BridgeError } from "./bridge.js";
import { confirmDialog } from "./dialog.js";
import { announce } from "./dom.js";
import { t } from "./i18n.js";
import { focusAfterRender } from "./render.js";
import { attached, changed, load, setAttach, store } from "./state.js";

const ACTIVE = ["queued", "running", "verifying"];
const WAITING = "waiting_for_input";

/** `busy` is `"start"`, `"stop"` or `null`. `status` is `[key, vars]`, translated when shown. */
export const runnerUi = { busy: null, status: null, error: null };

/** A stop that the bridge could not settle keeps Start unavailable until the runner exits. */
export function stopUnresolved() {
  return store.attach?.code === "shutdown_unconfirmed";
}

/** Start is offered only for a stopped or stale runner whose stop is settled (contract 3.3, step 5). */
export function startable() {
  return ["stopped", "stale"].includes(store.attach?.state) && !stopUnresolved();
}

/** Stop is offered for an attached runner that advertises `features.shutdown` (contract 3.2). */
export function stoppable() {
  return attached() && store.attach?.features?.shutdown === true;
}

function clear() {
  runnerUi.status = null;
  runnerUi.error = null;
}

function finish(status, focusKey) {
  runnerUi.busy = null;
  runnerUi.status = status;
  if (status) announce(t(...status));
  if (focusKey) focusAfterRender(focusKey);
  changed();
}

/** Start the runner, then move focus to `focusKey` (Stop by default) once attached. */
export async function startRunner(focusKey = "runner-stop") {
  clear();
  runnerUi.busy = "start";
  runnerUi.status = ["runner.starting"];
  changed();
  try {
    setAttach(await bridge.runnerStart());
  } catch (error) {
    runnerUi.error = error instanceof BridgeError ? error : new BridgeError(null);
    // Focus returns to the control that started the action; the notice names the code.
    finish(null, document.querySelector('[data-k="runner-start"]') ? "runner-start" : "banner-start");
    return;
  }
  if (attached()) {
    await load();
    finish(["runner.started"], focusKey);
  } else {
    finish(null, null);
  }
}

/** The confirmation sentences from the first page of active summaries (contract 3.1). */
function stopSentences(page) {
  const more = page.next_cursor ? "+" : "";
  const active = page.items.filter((item) => ACTIVE.includes(item.state)).length;
  const waiting = page.items.filter((item) => item.state === WAITING).length;
  const sentences = [];
  if (active > 0) sentences.push(active === 1 && !more ? t("runner.stop.active.one") : t("runner.stop.active", { n: `${active}${more}` }));
  if (waiting > 0) sentences.push(waiting === 1 && !more ? t("runner.stop.waiting.one") : t("runner.stop.waiting", { n: `${waiting}${more}` }));
  if (!sentences.length) sentences.push(t("runner.stop.idle"));
  sentences.push(t("runner.stop.after"));
  return sentences;
}

const OUTCOME_FOCUS = { stopped: "runner-start", replaced: "runner-stop", not_confirmed: "runner-stop" };

/** Confirm with the active counts, then send one Stop for the attached instance. */
export async function stopRunner() {
  clear();
  const instance = store.attach?.instance_id;
  let page;
  try {
    page = (await bridge.runSummariesList([...ACTIVE, WAITING])).data;
  } catch (error) {
    runnerUi.error = error instanceof BridgeError ? error : new BridgeError(null);
    finish(null, "runner-stop");
    return;
  }
  const choice = await confirmDialog({
    title: t("runner.stop.title"),
    body: stopSentences(page),
    actions: [
      { id: "cancel", label: t("action.cancel"), autofocus: true },
      { id: "stop", label: t("runner.stop.confirm"), kind: "danger" },
    ],
    restore: () => document.querySelector('[data-k="runner-stop"]'),
  });
  if (choice !== "stop") return;
  // The instance may have changed while the dialog was open. Stop only what the owner confirmed.
  if (store.attach?.instance_id !== instance || !stoppable()) {
    finish(["runner.stop.changed"], null);
    return;
  }
  runnerUi.busy = "stop";
  runnerUi.status = ["runner.stop.sending"];
  changed();
  let result;
  try {
    result = await bridge.runnerStop(instance);
  } catch (error) {
    runnerUi.error = error instanceof BridgeError ? error : new BridgeError(null);
    finish(null, stoppable() ? "runner-stop" : "runner-reconnect");
    return;
  }
  setAttach(result.attach);
  if (attached()) await load();
  finish([`runner.outcome.${result.outcome}`, { status: result.exit_status ?? "" }], OUTCOME_FOCUS[result.outcome] ?? "runner-reconnect");
}
