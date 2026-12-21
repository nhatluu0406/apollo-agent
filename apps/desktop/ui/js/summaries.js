// Run summaries for Home and the Inbox (bridge contract 4.5). The bridge polls the first pages of
// the visible surfaces and emits a page only when it changed, so entering a surface also reads once.

import { bridge, BridgeError } from "./bridge.js";
import { attached, readHeld, revocationCount, seeSummaries, store, withoutLabels } from "./state.js";

/** The Home queries, matching the bridge's polled queries. */
const QUERIES = {
  inbox: { pending_decisions: true, limit: 20 },
  running: { state: ["queued", "running", "verifying"], limit: 20 },
  recent: { terminal_only: true, limit: 5 },
};
export const HOME_SURFACES = ["home_needs_you", "home_running", "home_recent"];

/** Per query: the last known page and the last read failure. */
export const summaries = {};
let profile = null;

function slot(query) {
  summaries[query] ??= { page: null, error: null, version: 0 };
  return summaries[query];
}

/** Pages never cross profiles. */
export function syncProfile() {
  const current = store.attach?.profile_id ?? null;
  if (current && profile && current !== profile) for (const query of Object.keys(summaries)) delete summaries[query];
  profile = current ?? profile;
}

/**
 * A page that the bridge pushed. Returns whether it belongs to this attach. The bridge may have
 * asked for it before a revocation that is now observed, so from then on a push only says that
 * something changed, and the pages are read again.
 */
export async function takeSummaries(event, changed) {
  if (!(event.query in QUERIES) || event.g < (store.attach?.g ?? 0)) return false;
  if (revocationCount()) {
    await readSummaries(changed);
    return true;
  }
  seeSummaries(event.data.items);
  const target = slot(event.query);
  Object.assign(target, { page: event.data, error: null, version: target.version + 1 });
  // A waiting attempt that lost a grant only drops out of the Inbox page: look for it.
  if (event.query !== "running") await readHeld();
  changed();
  return true;
}

export async function readSummaries(changed) {
  if (!attached()) return;
  const held = readHeld();
  await Promise.all(
    Object.entries(QUERIES).map(async ([query, args]) => {
      const target = slot(query);
      const before = target.version;
      const observed = revocationCount();
      // Only the latest read of a query is applied.
      const serial = (target.serial = (target.serial ?? 0) + 1);
      let next;
      try {
        next = { page: (await bridge.runSummariesQuery(args)).data, error: null };
      } catch (error) {
        next = { error: error instanceof BridgeError ? error : new BridgeError(null) };
      }
      // A page that the bridge emitted during this read is newer. A read that spans a revocation
      // is dropped: the revocation starts another one.
      if (target.version !== before || target.serial !== serial || observed !== revocationCount()) return;
      Object.assign(target, next);
      if (next.page) seeSummaries(next.page.items);
    }),
  );
  await held;
  changed();
}

/** A lost grant: the labels go at once. Returns whether anything was read, to be read again. */
export function hideLabels() {
  for (const target of Object.values(summaries)) {
    if (!target.page) continue;
    Object.assign(target, { page: { ...target.page, items: target.page.items.map(withoutLabels) }, version: target.version + 1 });
  }
  return Object.keys(summaries).length > 0;
}

/** Attempts of the Inbox page that wait for an answer. */
export function pendingDecisions() {
  return (summaries.inbox?.page?.items ?? []).filter((run) => run.pending_decision);
}

/** Drop a decision that the runner confirmed as answered, ahead of the next poll. */
export function settledDecision(decisionId) {
  const slot = summaries.inbox;
  if (!slot?.page) return;
  const items = slot.page.items.filter((run) => run.pending_decision?.decision_id !== decisionId);
  Object.assign(slot, { page: { ...slot.page, items }, version: slot.version + 1 });
}

/**
 * Drop a run from the cached Inbox page when a fresh summary shows it no longer waits for input.
 * The bridge polls on its own schedule; expiry and denial can settle the attempt before the next
 * inbox push, which would otherwise leave a stale badge. Runs that still have `pending_decision` are
 * left to the poll so focus reads do not replace open controls.
 */
export function reconcileInboxRun(run) {
  const slot = summaries.inbox;
  if (!slot?.page || run.pending_decision) return false;
  const before = slot.page.items;
  const items = before.filter((item) => item.run_id !== run.run_id);
  if (items.length === before.length) return false;
  Object.assign(slot, { page: { ...slot.page, items }, version: slot.version + 1 });
  return true;
}
