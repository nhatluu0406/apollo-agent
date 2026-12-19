// The one attempt on screen, shared by Chat and the Inbox detail: its summary by exact run ID and,
// while it is not terminal, a watch of that run. A watch message only says that something changed;
// what is shown always comes from the summary, which applies current read authority.

import { bridge, BridgeError } from "./bridge.js";
import { rerender } from "./render.js";
import { attached, store } from "./state.js";

const TERMINAL = ["succeeded", "failed", "cancelled", "interrupted"];
const EMPTY = { key: null, runId: null, run: null, error: null, busy: false, again: false, watching: false, events: [] };
let shown = { ...EMPTY };

export function terminal(run) {
  return TERMINAL.includes(run.state);
}

/**
 * `asked` is a read the owner or a new entry waits for, which shows that it is in flight. Any other
 * read renders only when the answer differs: a render replaces the controls, and one that runs
 * between a press and its release, as on a click that also focuses the window, loses the click.
 */
async function read(target, asked = false) {
  if (target.busy) {
    // A change that arrives during a read needs one more.
    target.again = true;
    return;
  }
  target.busy = true;
  const seen = () => JSON.stringify([target.run, target.error?.code ?? null]);
  const before = seen();
  if (asked) rerender();
  do {
    target.again = false;
    try {
      target.run = (await bridge.runSummaryGet(target.runId)).data;
      target.error = null;
    } catch (error) {
      target.error = error instanceof BridgeError ? error : new BridgeError(null);
      // The runner refuses this attempt, so what it showed before goes too.
      if (["not_found", "invalid_request", "grant_revoked"].includes(target.error.code)) target.run = null;
    }
  } while (target.again && shown === target);
  target.busy = false;
  if (shown !== target) return;
  if (target.run && !terminal(target.run) && !target.watching) {
    target.watching = true;
    bridge.watchOpen(target.runId).catch(() => {
      target.watching = false;
    });
  }
  if (asked || seen() !== before) rerender();
}

function close(target) {
  if (target.runId && target.watching) bridge.watchClose(target.runId).catch(() => {});
  target.watching = false;
}

/** Leave the attempt: the next route that shows one reads it again. */
export function releaseRun() {
  close(shown);
  shown = { ...EMPTY };
}

/** The attempt `runId`, reading it on entry and again on each new runner generation. */
export function useRun(runId) {
  const same = shown.runId === runId;
  // A lost runner keeps what was last seen.
  const key = attached() ? `${runId}:${store.attach.g}` : same ? shown.key : null;
  if (!same || shown.key !== key) {
    if (!same) close(shown);
    const kept = same ? { run: shown.run, events: shown.events, watching: shown.watching } : {};
    const target = { ...EMPTY, events: [], ...kept, key, runId };
    shown = target;
    if (attached()) queueMicrotask(() => read(target, !target.run));
  }
  return shown;
}

/** Read the attempt on screen again, for example after a mutation or when the window gains focus. */
export function refreshRun(asked = false) {
  return shown.runId && attached() ? read(shown, asked) : Promise.resolve();
}

/** A message of the bridge's watch. */
export function applyWatch(message) {
  if (message.run_id !== shown.runId) return;
  if (message.kind === "event") {
    const event = message.data;
    if (shown.events.some((known) => known.seq === event.seq)) return;
    shown.events = [...shown.events, event];
    // A new progress line shows even when the summary reads the same.
    rerender();
  } else if (message.kind !== "snapshot" && message.kind !== "closed") {
    // `closed`: a terminal watch is done, and a refusal shows in the next read. It is not reopened
    // on this entry, so a refused watch cannot loop.
    return;
  }
  refreshRun();
}
