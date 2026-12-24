// The one attempt on screen, shared by Chat and the Inbox detail: its summary by exact run ID and,
// while it is not terminal, a watch of that run. A watch message only says that something changed;
// what is shown always comes from the summary, which applies current read authority.

import { bridge, BridgeError } from "./bridge.js";
import { rerender } from "./render.js";
import { reconcileInboxRun } from "./summaries.js";
import { attached, onRevocation, revocationCount, revocationObserved, seeSummaries, store, withoutLabels } from "./state.js";

const TERMINAL = ["succeeded", "failed", "cancelled", "interrupted"];
/** States from which the runner accepts an explicit retry. */
export const RETRYABLE = ["failed", "cancelled", "interrupted"];
/**
 * `latest` is the newest attempt of the task, once read. `seq` is the last watch position received,
 * and `recovering` holds from a new runner generation until the attempt is read and caught up.
 */
const EMPTY = { key: null, runId: null, run: null, error: null, busy: false, again: false, watching: false, events: [], latest: null, seq: 0, recovering: false, workflow: null, workflowDone: false };
let shown = { ...EMPTY };

export function terminal(run) {
  return TERMINAL.includes(run.state);
}

/** The newest attempt of the task, by attempt number. */
export async function latestAttempt(taskId) {
  const items = (await bridge.runSummariesQuery({ task_id: taskId, limit: 100 })).data.items;
  return items.reduce((newest, run) => (!newest || run.attempt_number > newest.attempt_number ? run : newest), null);
}

/**
 * The reviewed report record of the attempt from its snapshot (workflows contract 6), `false` for
 * a comparison. A comparison and a settled report are read once; a failed read keeps the last one.
 */
async function readWorkflow(target) {
  if (target.workflow === false || target.workflowDone) return;
  try {
    const snapshot = (await bridge.runGet(target.runId)).data;
    target.workflow = snapshot.workflow ?? false;
    target.workflowDone = terminal(snapshot);
  } catch {
    // Shown again after the next read.
  }
}

/** Whether what was received reaches the cursor the runner has now. */
async function caughtUp(target) {
  if (terminal(target.run) || !target.seq) return true;
  return target.seq >= (await bridge.runGet(target.runId)).data.cursor_seq;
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
  const seen = () => JSON.stringify([target.run, target.error?.code ?? null, target.latest?.run_id ?? null, target.recovering, target.workflow]);
  const before = seen();
  if (asked) rerender();
  do {
    target.again = false;
    const observed = revocationCount();
    try {
      const answer = (await bridge.runSummaryGet(target.runId)).data;
      // A grant was lost during the read, so labels in this answer may predate it: read again.
      if (observed !== revocationCount() && answer.goal !== undefined && answer.goal !== null) {
        target.again = true;
        continue;
      }
      target.run = answer;
      target.error = null;
      seeSummaries([target.run]);
      await readWorkflow(target);
      if (reconcileInboxRun(answer)) rerender();
      if (RETRYABLE.includes(target.run.state)) target.latest = await latestAttempt(target.run.task_id);
      if (target.recovering && (await caughtUp(target))) target.recovering = false;
    } catch (error) {
      target.error = error instanceof BridgeError ? error : new BridgeError(null);
      // The runner refuses this attempt, so what it showed before goes too.
      if (["not_found", "invalid_request", "grant_revoked"].includes(target.error.code)) target.run = null;
      if (target.error.code === "grant_revoked") revocationObserved();
    }
  } while (target.again && shown === target);
  target.busy = false;
  if (shown !== target) return;
  // A settled attempt is watched once as well: the bridge replays its events and closes the watch.
  if (target.run && !target.watching) {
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
    // The newest attempt is read again: another one may have been admitted meanwhile.
    const kept = same ? { run: shown.run, events: shown.events, watching: shown.watching, seq: shown.seq, recovering: Boolean(shown.run) && attached(), workflow: shown.workflow, workflowDone: shown.workflowDone } : {};
    const target = { ...EMPTY, events: [], ...kept, key, runId };
    shown = target;
    if (attached()) queueMicrotask(() => read(target, !target.run));
  }
  return shown;
}

// The attempt on screen loses its labels at once, and the runner answers for it again.
onRevocation(() => {
  if (shown.run?.goal === undefined || shown.run.goal === null) return;
  shown.run = withoutLabels(shown.run);
  queueMicrotask(() => {
    rerender();
    refreshRun();
  });
});

/** The attempt that is on screen, as last read. Reads nothing. */
export function shownRun() {
  return shown;
}

/** Read the attempt on screen again, for example after a mutation or when the window gains focus. */
export function refreshRun(asked = false) {
  return shown.runId && attached() ? read(shown, asked) : Promise.resolve();
}

/** A message of the bridge's watch. */
export function applyWatch(message) {
  // A delivery of an older runner generation is stale.
  if (message.run_id !== shown.runId || message.g < (store.attach?.g ?? 0)) return;
  if (message.kind === "event") shown.seq = Math.max(shown.seq, message.data.seq);
  else if (message.kind === "snapshot") shown.seq = Math.max(shown.seq, message.data.cursor_seq);
  else if (message.kind === "closed") shown.recovering = false;
  // The watch of a settled attempt only replays its events: the summary already says how it ended.
  const replayed = Boolean(shown.run) && terminal(shown.run) && (message.kind === "event" || message.kind === "snapshot" || message.reason === "terminal");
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
  if (!replayed) refreshRun();
}
